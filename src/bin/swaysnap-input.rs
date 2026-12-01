//! Privileged, read-only input broker. Only fixed gesture tokens leave stdout.
use libc::{c_char,c_int,c_uint,c_void,dev_t};
use std::{collections::HashSet,ffi::CStr,io::{self,Write},time::{Duration,Instant}};
type P=*mut c_void;
#[repr(C)]
struct Interface {
    open:unsafe extern "C" fn(*const c_char,c_int,P)->c_int,
    close:unsafe extern "C" fn(c_int,P),
}
#[link(name="libudev.so.1",kind="dylib",modifiers="+verbatim")]
extern "C" {
    fn udev_new()->P;
    fn udev_unref(u:P)->P;
    fn udev_device_new_from_devnum(u:P,kind:c_char,num:dev_t)->P;
    fn udev_device_get_property_value(d:P,key:*const c_char)->*const c_char;
    fn udev_device_unref(d:P)->P;
}
#[link(name="libinput.so.10",kind="dylib",modifiers="+verbatim")]
extern "C" {
    fn libinput_udev_create_context(i:*const Interface,data:P,u:P)->P;
    fn libinput_udev_assign_seat(li:P,seat:*const c_char)->c_int;
    fn libinput_unref(li:P)->P;
    fn libinput_get_fd(li:P)->c_int;
    fn libinput_dispatch(li:P)->c_int;
    fn libinput_get_event(li:P)->P;
    fn libinput_event_get_type(e:P)->c_int;
    fn libinput_event_get_device(e:P)->P;
    fn libinput_event_destroy(e:P);
    fn libinput_device_get_name(d:P)->*const c_char;
    fn libinput_device_get_sysname(d:P)->*const c_char;
    fn libinput_device_config_tap_get_finger_count(d:P)->c_int;
    fn libinput_device_config_tap_set_enabled(d:P,v:c_int)->c_int;
    fn libinput_device_config_tap_set_drag_enabled(d:P,v:c_int)->c_int;
    fn libinput_event_get_pointer_event(e:P)->P;
    fn libinput_event_pointer_get_button(e:P)->c_uint;
    fn libinput_event_pointer_get_button_state(e:P)->c_int;
}
unsafe fn pointer_device(u:P,num:dev_t)->bool {
    let d=udev_device_new_from_devnum(u,b'c' as c_char,num);
    if d.is_null(){return false;}
    let mouse=udev_device_get_property_value(d,c"ID_INPUT_MOUSE".as_ptr());
    let touch=udev_device_get_property_value(d,c"ID_INPUT_TOUCHPAD".as_ptr());
    let ok=[mouse,touch].into_iter().any(|p|!p.is_null()&&CStr::from_ptr(p).to_bytes()==b"1");
    udev_device_unref(d);ok
}
unsafe extern "C" fn open_restricted(path:*const c_char,flags:c_int,u:P)->c_int {
    if path.is_null()||u.is_null(){return -libc::EINVAL;}
    let bytes=CStr::from_ptr(path).to_bytes();
    let Some(suffix)=bytes.strip_prefix(b"/dev/input/event") else{return -libc::EACCES;};
    if suffix.is_empty()||!suffix.iter().all(u8::is_ascii_digit){return -libc::EACCES;}
    let mut stat:libc::stat=std::mem::zeroed();
    if libc::lstat(path,&mut stat)!=0{return -io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);}
    if stat.st_mode&libc::S_IFMT!=libc::S_IFCHR || !pointer_device(u,stat.st_rdev){return -libc::EACCES;}
    let fd=libc::open(path,libc::O_RDONLY|libc::O_CLOEXEC|libc::O_NOFOLLOW|(flags&libc::O_NONBLOCK));
    if fd<0{return -io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);}
    let mut actual:libc::stat=std::mem::zeroed();
    if libc::fstat(fd,&mut actual)!=0||actual.st_mode&libc::S_IFMT!=libc::S_IFCHR||actual.st_rdev!=stat.st_rdev||actual.st_ino!=stat.st_ino||actual.st_dev!=stat.st_dev {
        libc::close(fd);return -libc::EACCES;
    }
    fd
}
unsafe extern "C" fn close_restricted(fd:c_int,_:P){libc::close(fd);}
static INTERFACE:Interface=Interface{open:open_restricted,close:close_restricted};
struct Udev(P);
impl Drop for Udev{fn drop(&mut self){unsafe{udev_unref(self.0);}}}
struct Context(P);
impl Drop for Context{fn drop(&mut self){unsafe{libinput_unref(self.0);}}}
struct Event(P);
impl Drop for Event{fn drop(&mut self){unsafe{libinput_event_destroy(self.0);}}}
#[derive(Default)]
struct Buttons {held:HashSet<(usize,u32)>,active:bool}
#[derive(Debug,PartialEq,Eq)]
enum Signal{Press,Release,Cancel,Motion}
impl Signal{fn token(&self)->&'static str{match self{Self::Press=>"press",Self::Release=>"release",Self::Cancel=>"cancel",Self::Motion=>"motion"}}}
impl Buttons{
    fn change(&mut self,device:usize,button:u32,pressed:bool)->Option<Signal>{
        let key=(device,button);
        if pressed {
            if !self.held.insert(key){return None;}
            if self.held.len()==1 && button==272 {self.active=true;return Some(Signal::Press);}
            if self.active || button!=272 {self.active=false;return Some(Signal::Cancel);}
        } else if self.held.remove(&key)&&self.active&&button==272 {
            self.active=false;return Some(Signal::Release);
        }
        None
    }
    fn motion(&self)->bool {self.active}
    fn remove(&mut self,device:usize)->Option<Signal>{
        let touched=self.held.iter().any(|(d,_)|*d==device);
        self.held.retain(|(d,_)|*d!=device);
        if touched&&self.active {self.active=false;Some(Signal::Cancel)}else{None}
    }
}
// Coalesce pointer activity without transmitting coordinates or event counts.
// Keep a trailing notification even when the final motion falls in the throttle window.
const MOTION_INTERVAL:Duration=Duration::from_millis(30);
#[derive(Default)]
struct Motion { pending:bool, last:Option<Instant> }
impl Motion {
    fn note(&mut self) {self.pending=true;}
    fn reset(&mut self) {*self=Self::default();}
    fn deadline(&self,now:Instant)->Option<Instant> {
        self.pending.then(||self.last.map_or(now,|at|at+MOTION_INTERVAL))
    }
    fn take(&mut self,now:Instant)->bool {
        if self.deadline(now).is_some_and(|at|now>=at) {
            self.pending=false;self.last=Some(now);true
        }else{false}
    }
}
fn emit(out:&mut impl Write,s:Signal)->io::Result<()> {writeln!(out,"{}",s.token())?;out.flush()}
unsafe fn label(d:P)->String{
    let p=libinput_device_get_name(d);let n=libinput_device_get_sysname(d);
    if p.is_null()||n.is_null(){return "unknown pointer".into();}
    format!("{} {:?}",CStr::from_ptr(n).to_string_lossy(),CStr::from_ptr(p).to_string_lossy())
}
fn run(debug:bool)->io::Result<()> {unsafe{
    let u=udev_new();if u.is_null(){return Err(io::Error::other("udev_new failed"));}let u=Udev(u);
    let li=libinput_udev_create_context(&INTERFACE,u.0,u.0);
    if li.is_null(){return Err(io::Error::other("libinput context failed"));}let li=Context(li);
    if libinput_udev_assign_seat(li.0,c"seat0".as_ptr())!=0{return Err(io::Error::other("cannot assign seat0"));}
    let mut buttons=Buttons::default();let mut motion=Motion::default();let mut out=io::stdout().lock();
    writeln!(out,"ready-v2")?;out.flush()?;
    eprintln!("[INPUT] listening on seat0; automatic pointer discovery; no coordinates or raw input forwarded");
    loop{
        if libinput_dispatch(li.0)<0{return Err(io::Error::other("libinput dispatch failed"));}
        loop{
            let e=libinput_get_event(li.0);if e.is_null(){break;}let e=Event(e);
            let kind=libinput_event_get_type(e.0);
            if !matches!(kind,1|2|400|401|402){continue;}
            let d=libinput_event_get_device(e.0);if d.is_null(){continue;}
            match kind{
                1=>{
                    if debug{eprintln!("[INPUT] attached {}",label(d));}
                    if libinput_device_config_tap_get_finger_count(d)>0{
                        let a=libinput_device_config_tap_set_enabled(d,1);
                        let b=libinput_device_config_tap_set_drag_enabled(d,1);
                        if debug||a!=0||b!=0{eprintln!("[INPUT] tap={a}, drag={b} (0=success)");}
                    }
                },
                2=>{if debug{eprintln!("[INPUT] removed {}",label(d));}let _=buttons.remove(d as usize);buttons.active=false;motion.reset();emit(&mut out,Signal::Cancel)?;},
                400|401=>{if buttons.motion(){motion.note();}},
                402=>{
                    let p=libinput_event_get_pointer_event(e.0);if p.is_null(){continue;}
                    let button=libinput_event_pointer_get_button(p);
                    let state=libinput_event_pointer_get_button_state(p);
                    if let Some(s)=buttons.change(d as usize,button,state==1){motion.reset();if debug{eprintln!("[INPUT] {} {}",label(d),s.token());}emit(&mut out,s)?;}
                },_=>{}
            }
        }
        if buttons.motion() && motion.take(Instant::now()){emit(&mut out,Signal::Motion)?;}
        let timeout=motion.deadline(Instant::now()).map(|at|at.saturating_duration_since(Instant::now()).as_millis() as i32+1).unwrap_or(-1);
        let mut fds=[libc::pollfd{fd:libinput_get_fd(li.0),events:libc::POLLIN,revents:0},libc::pollfd{fd:libc::STDOUT_FILENO,events:0,revents:0}];
        let n=libc::poll(fds.as_mut_ptr(),2,timeout);
        if n<0{let e=io::Error::last_os_error();if e.kind()==io::ErrorKind::Interrupted{continue;}return Err(e);}
        if fds[1].revents&(libc::POLLERR|libc::POLLHUP|libc::POLLNVAL)!=0{return Ok(());}
        if fds[0].revents&(libc::POLLERR|libc::POLLHUP|libc::POLLNVAL)!=0{return Err(io::Error::other("libinput descriptor failed"));}
    }
}}
fn main()->io::Result<()> {
    let mut debug=false;
    for arg in std::env::args().skip(1){match arg.as_str(){"--debug"=>debug=true,"--version"=>{println!("swaysnap-input {}",env!("CARGO_PKG_VERSION"));return Ok(());},_=>return Err(io::Error::other("usage: swaysnap-input [--debug|--version]"))}}
    if unsafe{libc::geteuid()}!=0{return Err(io::Error::other("test broker needs root; run only this binary via sudo"));}
    // Do not allow a root core dump to contain input library state.
    if unsafe{libc::prctl(libc::PR_SET_DUMPABLE,0,0,0,0)}!=0{return Err(io::Error::last_os_error());}
    match run(debug){Err(e) if e.kind()==io::ErrorKind::BrokenPipe=>Ok(()),r=>r}
}
#[cfg(test)]mod tests{use super::*;
    #[test]fn motion_only_during_unambiguous_left_hold(){
        let mut b=Buttons::default();assert!(!b.motion());b.change(1,272,true);assert!(b.motion());
        b.change(1,273,true);assert!(!b.motion());b.change(1,272,false);b.change(1,273,false);
        b.change(1,272,true);assert!(b.motion());b.change(1,272,false);assert!(!b.motion());
    }
    #[test]fn motion_coalescing_keeps_trailing_notification(){
        let t=Instant::now();let mut m=Motion::default();assert!(!m.take(t));m.note();assert!(m.take(t));
        m.note();m.note();assert!(!m.take(t+Duration::from_millis(29)));
        assert!(m.take(t+MOTION_INTERVAL));assert!(!m.take(t+MOTION_INTERVAL));
        m.note();m.reset();assert!(!m.take(t+MOTION_INTERVAL*2));
    }
    #[test]fn ordinary(){let mut b=Buttons::default();assert_eq!(b.change(1,272,true),Some(Signal::Press));assert_eq!(b.change(1,272,true),None);assert_eq!(b.change(1,272,false),Some(Signal::Release));}
    #[test]fn overlapping(){let mut b=Buttons::default();assert_eq!(b.change(1,272,true),Some(Signal::Press));assert_eq!(b.change(2,272,true),Some(Signal::Cancel));assert_eq!(b.change(1,272,false),None);assert_eq!(b.change(2,272,false),None);assert_eq!(b.change(2,272,true),Some(Signal::Press));}
    #[test]fn removal(){let mut b=Buttons::default();b.change(1,272,true);assert_eq!(b.remove(1),Some(Signal::Cancel));assert!(b.held.is_empty());}
    #[test]fn other_button(){let mut b=Buttons::default();b.change(1,272,true);assert_eq!(b.change(1,273,true),Some(Signal::Cancel));assert_eq!(b.change(1,272,false),None);}
}
