mod cursor;
mod dwell;
mod geometry;
mod ipc;
mod preview;
mod sampling;

use dwell::Dwell;
use sampling::Sampling;
use geometry::{detect, target, Rect, Zone};
use std::{env, io, time::{Duration,Instant}};

const VERSION:&str=env!("CARGO_PKG_VERSION");
const SETTLE:Duration=Duration::from_millis(80);
const MAX_DRAG:Duration=Duration::from_secs(120);
const HELP:&str="swaysnap 0.3.6 — edge snapping for floating Sway windows\n\
Usage:\n  swaysnap --check\n  swaysnap [--debug] [--dry-run] [--tile]\n\
Options:\n  --dwell-ms N      Initial continuous edge hold in ms (default 400; 0..5000)\n  --threshold N     Cursor edge zone width in logical pixels (default 20)\n  --margin N        Outer placement margin (default 0)\n  --gap N           Gap between snapped halves/quarters (default 0)\n  --inset-left N    Extra left placement inset (default 0)\n  --inset-right N   Extra right placement inset (default 0)\n  --inset-top N     Extra top placement inset (default 0)\n  --inset-bottom N  Extra bottom placement inset (default 0)\n  --tile            Switch floating off at any snap zone (experimental)\n  --allow-scratchpad-tile  Allow tiling to remove visible scratchpad membership\n  --no-preview      Do not display the overlay\n  --dry-run         Report the planned action without changing windows\n  --debug           Report drag detection and geometry\n  --version         Print version\n  --help            Print this help\n\
Run as your normal Sway user; reads button and motion tokens from swaysnap-input on stdin.\n";

#[derive(Debug,PartialEq,Eq)]
enum Action { Help, Version, Check, Run }
#[derive(Debug)]
struct Options { action:Action, debug:bool, dry_run:bool, tile:bool, allow_scratchpad_tile:bool, no_preview:bool, threshold:i32, dwell:Duration, margin:i32, gap:i32, inset:[i32;4] }
fn invalid(msg:impl Into<String>)->io::Error {io::Error::new(io::ErrorKind::InvalidInput,msg.into())}
fn parse(args:impl IntoIterator<Item=String>)->io::Result<Options> {
    let mut opt=Options{action:Action::Help,debug:false,dry_run:false,tile:false,allow_scratchpad_tile:false,no_preview:false,threshold:20,dwell:Duration::from_millis(400),margin:0,gap:0,inset:[0;4]};
    let mut args=args.into_iter();
    let mut action=None;
    while let Some(arg)=args.next() {
        let a=match arg.as_str() {
            "--help"|"-h"=>Some(Action::Help),
            "--version"|"-V"=>Some(Action::Version),
            "--check"=>Some(Action::Check),
            "--run"=>Some(Action::Run),
            "--debug"=>{opt.debug=true;None},
            "--dry-run"=>{opt.dry_run=true;None},
            "--tile"=>{opt.tile=true;None},
            "--allow-scratchpad-tile"=>{opt.allow_scratchpad_tile=true;None},
            "--no-preview"=>{opt.no_preview=true;None},
            "--dwell-ms"=>{
                let n=args.next().ok_or_else(||invalid("--dwell-ms needs a number"))?.parse::<u64>().map_err(|_|invalid("invalid --dwell-ms"))?;
                if n>5000{return Err(invalid("--dwell-ms: use 0..5000"));}
                opt.dwell=Duration::from_millis(n);None
            },
            "--threshold"|"--margin"|"--gap"|"--inset-left"|"--inset-right"|"--inset-top"|"--inset-bottom"=>{
                let n=args.next().ok_or_else(||invalid(format!("{arg} needs a number")))?.parse::<i32>().map_err(|_|invalid(format!("invalid {arg}")))?;
                if !(0..=500).contains(&n) || (arg=="--threshold" && n==0) {return Err(invalid(format!("{arg}: use 0..500 (threshold 1..500)")));}
                match arg.as_str(){"--threshold"=>opt.threshold=n,"--margin"=>opt.margin=n,"--gap"=>opt.gap=n,"--inset-left"=>opt.inset[0]=n,"--inset-top"=>opt.inset[1]=n,"--inset-right"=>opt.inset[2]=n,_=>opt.inset[3]=n};None
            },
            _=>return Err(invalid(format!("unknown argument {arg}; use --help"))),
        };
        if let Some(a)=a {if action.replace(a).is_some(){return Err(invalid("choose exactly one action"));}}
    }
    opt.action=action.unwrap_or(Action::Run);
    Ok(opt)
}

struct Drag { before:Vec<ipc::Window>, started:Instant, dwell:Dwell<ZoneKey>, sampling:Sampling }
fn debug(opt:&Options,msg:std::fmt::Arguments<'_>){if opt.debug{eprintln!("[DEBUG] {msg}");}}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Plan {window:ipc::Window, zone:Zone, rect:Option<Rect>}
fn plan(client:&mut ipc::Client,drag:&Drag,opt:&Options,report:bool, cursor:impl FnOnce()->io::Result<Option<cursor::Position>>)->io::Result<Option<Plan>> {
    if drag.started.elapsed()>MAX_DRAG {return Ok(None);}
    let after=client.snapshot()?;
    if report {
        for w in &after {debug(opt,format_args!("release candidate id={} output={} rect={:?} focused={} scratchpad={}",w.id,w.output,w.rect,w.focused,w.scratchpad));}
    }
    let (old,new)=match ipc::moved(&drag.before,&after) {
        Ok(pair)=>pair,
        Err(reason)=>{if report{debug(opt,format_args!("skip: {reason}"));}return Ok(None);}
    };
    let Some(pos)=cursor()? else{return Ok(None)};
    // Do not place on the wrong output during a workspace transition.
    if pos.output!=new.output {return Ok(None);}
    let Some(point)=pos.logical(new.output_rect) else{return Ok(None)};
    let zone=detect(point,new.output_rect,opt.threshold);
    debug(opt,format_args!("cursor output={} logical=({}, {}) zone={zone:?}",pos.output,point.x,point.y));
    if report {debug(opt,format_args!("move id={} output={} -> {}; before={:?}; after={:?}; screen={:?}; workspace={:?}; zone={zone:?}",new.id,old.output,new.output,old.rect,new.rect,new.output_rect,new.area));}
    let Some(zone)=zone else{return Ok(None)};
    if (opt.tile || zone==Zone::Top) && new.scratchpad && !opt.allow_scratchpad_tile {
        if report {debug(opt,format_args!("skip: tiling would remove window {} from scratchpad; use --allow-scratchpad-tile to opt in",new.id));}
        return Ok(None);
    }
    let [l,t,r,b]=opt.inset.map(|v|v+opt.margin);
    let rect=if opt.tile || zone==Zone::Top {None} else {
        let area=new.area.inset(l,t,r,b).ok_or_else(||invalid("placement insets leave too little space"))?;
        Some(target(area,zone,opt.gap).ok_or_else(||invalid("target is too small"))?)
    };
    Ok(Some(Plan{window:new.clone(),zone,rect}))
}
fn preview_spec(p:&Plan)->preview::Spec {
    preview::Spec{output:p.window.output.clone(),output_rect:p.window.output_rect,
        rect:p.rect.unwrap_or(p.window.area),tile:p.rect.is_none()}
}
// The exact key is used for release validation. Continuous contact is a
// separate predicate: a new target along the same edge inherits activation.
#[derive(Clone,Debug,PartialEq,Eq)]
struct ZoneKey { id:u64, workspace:u64, area:Rect, zone:Zone, spec:preview::Spec }
fn zone_key(p:&Plan)->ZoneKey {
    ZoneKey{id:p.window.id,workspace:p.window.workspace,area:p.window.area,zone:p.zone,spec:preview_spec(p)}
}
fn same_contact(a:&ZoneKey,b:&ZoneKey)->bool {
    if a.id!=b.id || a.workspace!=b.workspace || a.area!=b.area
        || a.spec.output!=b.spec.output || a.spec.output_rect!=b.spec.output_rect {return false;}
    use Zone::*;
    // Adjacent parts of a side are continuous. The upper corners can also
    // connect to the top edge. An unsampled jump between opposite sides
    // (or from the bottom to the top) must not inherit activation.
    match (a.zone,b.zone) {
        (Left|TopLeft|BottomLeft,Left|TopLeft|BottomLeft) => true,
        (Right|TopRight|BottomRight,Right|TopRight|BottomRight) => true,
        (Top,Top|TopLeft|TopRight) | (TopLeft|TopRight,Top) => true,
        _ => false,
    }
}
fn finish(client:&mut ipc::Client,drag:Drag,armed:ZoneKey,opt:&Options,position:cursor::Position)->io::Result<()> {
    let Some(p)=plan(client,&drag,opt,true,||Ok(Some(position)))? else{debug(opt,format_args!("no snap action"));return Ok(())};
    if zone_key(&p)!=armed {debug(opt,format_args!("no snap action: zone changed after last armed sample"));return Ok(());}
    eprintln!("[INFO] window={} zone={:?} target={:?} mode={}{}",p.window.id,p.zone,p.rect,if p.rect.is_none(){"tile"}else{"snap"},if opt.dry_run{" (dry-run)"}else{""});
    if !opt.dry_run {
        let latest=client.snapshot()?;
        if !latest.iter().any(|w|w==&p.window) {eprintln!("[WARN] window changed before snap; skipped");return Ok(());}
        client.command(p.window.id,p.rect)?;
        eprintln!("[INFO] Sway accepted placement command");
    }
    Ok(())
}

fn run(opt:&Options)->io::Result<()> {
    if unsafe{libc::geteuid()}==0 {return Err(invalid("run swaysnap as the Sway user, not root"));}
    if unsafe{libc::isatty(libc::STDIN_FILENO)}==1 {return Err(invalid("pipe swaysnap-input into swaysnap; see README"));}
    let mut input=Vec::new();
    let mut client=ipc::Client::default();
    let initial=client.snapshot()?;
    cursor::Cursor::check()?;
    eprintln!("[INFO] swaysnap {VERSION}; input=libinput broker (stdin)");
    eprintln!("[INFO] ready; visible floating windows={}; threshold={}px; dwell={}ms; dry-run={}; Ctrl+C to stop",initial.len(),opt.threshold,opt.dwell.as_millis(),opt.dry_run);
    let mut drag:Option<Drag>=None;
    let mut pending:Option<(Drag,ZoneKey,Instant,cursor::Position)>=None;
    let mut session:Option<preview::Session>=None;
    let mut pointer=cursor::Cursor::default();
    let mut overlay:Option<preview::Preview>=None;
    let mut shown:Option<preview::Spec>=None;
    let mut preview_disabled=opt.no_preview;
    let mut broker_ready=false;
    loop {
        let deadline=pending.as_ref().map(|(_,_,at,_)|*at).or_else(|| drag.as_ref().map(|d| {
            let expires=d.started+MAX_DRAG;
            d.sampling.deadline().map_or(expires, |at| at.min(expires))
        }));
        let timeout=deadline.map(|at|at.saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128-1) as i32 + 1).unwrap_or(-1);
        let mut fd=libc::pollfd{fd:libc::STDIN_FILENO,events:libc::POLLIN,revents:0};
        // SAFETY: fd points to a live pollfd for exactly one descriptor.
        let n=unsafe{libc::poll(&mut fd,1,timeout)};
        if n<0 {let e=io::Error::last_os_error();if e.kind()==io::ErrorKind::Interrupted{continue;}return Err(e);}
        if fd.revents&(libc::POLLERR|libc::POLLNVAL|libc::POLLHUP)!=0 {return Err(io::Error::other("input broker pipe failed"));}
        if fd.revents&(libc::POLLIN|libc::POLLHUP)!=0 {
            let mut buf=[0u8;256];
            let len=unsafe{libc::read(libc::STDIN_FILENO,buf.as_mut_ptr().cast(),buf.len())};
            if len<0 {let e=io::Error::last_os_error();if e.kind()==io::ErrorKind::Interrupted{continue;}return Err(e);}
            if len==0 {return Err(io::Error::other("input broker disconnected; no pending snap applied"));}
            input.extend_from_slice(&buf[..len as usize]);
            while let Some(end)=input.iter().position(|&b|b==b'\n') {
                let line:Vec<u8>=input.drain(..=end).collect();
                if !broker_ready {
                    if line.as_slice()!=b"ready-v2\n" {return Err(invalid("input protocol mismatch; use swaysnap-input 0.3.4 or newer with protocol v2"));}
                    broker_ready=true;
                    continue;
                }
                match line.as_slice(){
                    b"motion\n"=>{if let Some(d)=drag.as_mut(){d.sampling.motion(Instant::now());}},
                    b"press\n"=>{pending=None;drag=None;pointer=cursor::Cursor::default();drop(overlay.take());session=None;shown=None;match client.snapshot(){
                        Ok(before) if !before.is_empty()=>{debug(opt,format_args!("left press; candidates={}",before.len()));for w in &before {debug(opt,format_args!("press candidate id={} output={} rect={:?} focused={} scratchpad={}",w.id,w.output,w.rect,w.focused,w.scratchpad));}let now=Instant::now();drag=Some(Drag{before,started:now,dwell:Dwell::new(opt.dwell,same_contact),sampling:Sampling::new(now)});},
                        Ok(_)=>debug(opt,format_args!("left press; no visible floating windows")),
                        Err(e)=>eprintln!("[WARN] cannot snapshot press: {e}"),
                    }},
                    b"release\n"=>{drop(overlay.take());session=None;shown=None;if let Some(d)=drag.take(){
                        if let Some(armed)=d.dwell.armed(Instant::now()).cloned() {
                            debug(opt,format_args!("left release; zone armed; waiting for compositor geometry"));
                            // Freeze the cursor at release, not after the geometry settle delay.
                            match pointer.sample(){
                                Ok(Some(position))=>pending=Some((d,armed,Instant::now()+SETTLE,position)),
                                Ok(None)=>debug(opt,format_args!("no cursor at release; no snap")),
                                Err(e)=>eprintln!("[WARN] cursor unavailable at release: {e}"),
                            }
                        } else {debug(opt,format_args!("left release; no armed zone; no snap action"));}
                    }pointer=cursor::Cursor::default();},
                    b"cancel\n"=>{drag=None;pending=None;pointer=cursor::Cursor::default();drop(overlay.take());session=None;shown=None;debug(opt,format_args!("broker cancelled drag"));},
                    _=>return Err(invalid("invalid input broker token")),
                }
            }
            if input.len()>16{return Err(invalid("input broker token too long"));}
        }
        // Motion requests samples; an edge candidate keeps the 60 ms cadence
        // even without motion, including --no-preview and rendering failures.
        if drag.as_ref().is_some_and(|d| d.started.elapsed()>=MAX_DRAG) {
            drag=None;pointer=cursor::Cursor::default();drop(overlay.take());session=None;shown=None;
        }
        if drag.as_ref().is_some_and(|d| d.sampling.due(Instant::now())) {
                let d=drag.as_mut().unwrap();
                let p=match plan(&mut client,d,opt,false,||pointer.sample()) {
                    Ok(p)=>p,
                    Err(e)=>{debug(opt,format_args!("preview plan unavailable: {e}"));None},
                };
                let key=p.as_ref().map(zone_key);
                let now=Instant::now();
                let change=d.dwell.observe(key,now);
                if change.reset {debug(opt,format_args!("dwell reset"));}
                if change.entered {debug(opt,format_args!("dwell started: window={} output={} zone={:?}; hold={}ms",p.as_ref().unwrap().window.id,p.as_ref().unwrap().window.output,p.as_ref().unwrap().zone,opt.dwell.as_millis()));}
                if change.armed {debug(opt,format_args!("edge armed after {}ms",opt.dwell.as_millis()));}
                if change.switched {debug(opt,format_args!("armed edge: zone switched to {:?} without dwell",p.as_ref().unwrap().zone));}
                let spec=if !preview_disabled && d.dwell.armed(now).is_some() {p.as_ref().map(preview_spec)}else{None};
                if spec!=shown {
                    drop(overlay.take());
                    shown=None;
                    if let Some(spec)=spec {
                        let result=(|| {
                            if session.is_none(){session=Some(preview::Session::new()?);}
                            session.as_mut().unwrap().show(&spec)
                        })();
                        match result {
                            Ok(p)=>{debug(opt,format_args!("preview: {spec:?}"));overlay=Some(p);shown=Some(spec);},
                            Err(e)=>{eprintln!("[WARN] preview unavailable: {e}; preview disabled until restart");preview_disabled=true;session=None;},
                        }
                    }
                }
                d.sampling.sampled(Instant::now(),p.is_some());
        }
        if pending.as_ref().is_some_and(|(_,_,at,_)|Instant::now()>=*at) {
            let (d,armed,_,position)=pending.take().unwrap();
            if let Err(e)=finish(&mut client,d,armed,opt,position){eprintln!("[WARN] snap skipped: {e}");}
        }
    }
}
fn main()->io::Result<()> {
    let opt=parse(env::args().skip(1))?;
    match &opt.action {
        Action::Help=>{print!("{HELP}");Ok(())},
        Action::Version=>{println!("swaysnap {VERSION}");Ok(())},
        Action::Check=>{cursor::Cursor::check()?;println!("Wayland cursor capture OK");let windows=ipc::Client::default().snapshot()?;println!("Sway IPC OK; visible floating windows={}",windows.len());for w in windows {println!("id={} rect={:?} workspace={} area={:?} output={} output_rect={:?} focused={} scratchpad={}",w.id,w.rect,w.workspace,w.area,w.output,w.output_rect,w.focused,w.scratchpad);}Ok(())},
        Action::Run=>run(&opt),
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn key(zone:Zone)->ZoneKey {
        let area=Rect{x:0,y:0,w:1920,h:1200};
        ZoneKey{id:33,workspace:49,area,zone,spec:preview::Spec{output:"DP-6".into(),output_rect:area,rect:target(area,zone,0).unwrap(),tile:zone==Zone::Top}}
    }
    #[test]fn production_edge_continuity(){
        use Zone::*;
        for (a,b) in [(TopLeft,Left),(Left,BottomLeft),(TopRight,Right),(Right,BottomRight),(TopLeft,Top),(TopRight,Top)] {
            assert!(same_contact(&key(a),&key(b)));
            assert!(same_contact(&key(b),&key(a)));
        }
        assert!(!same_contact(&key(Left),&key(Right)));
        assert!(!same_contact(&key(BottomLeft),&key(Top)));
        let a=key(TopLeft); let b=key(Left);
        assert_ne!(a,b); // release must still validate the exact latest zone
        let mut changed=b.clone();changed.spec.output="eDP-1".into();assert!(!same_contact(&a,&changed));
        let mut changed=b.clone();changed.id=75;assert!(!same_contact(&a,&changed));
        let mut changed=b.clone();changed.workspace=50;assert!(!same_contact(&a,&changed));
        let mut changed=b.clone();changed.area.h-=20;assert!(!same_contact(&a,&changed));
        let mut changed=b.clone();changed.spec.output_rect.y+=1200;assert!(!same_contact(&a,&changed));
    }
    #[test]fn dwell_cli(){
        assert_eq!(parse(Vec::<String>::new()).unwrap().dwell,Duration::from_millis(400));
        assert_eq!(parse(["--dwell-ms","600","--no-preview"].map(String::from)).unwrap().dwell,Duration::from_millis(600));
        assert_eq!(parse(["--dwell-ms","0"].map(String::from)).unwrap().dwell,Duration::ZERO);
        for arg in ["-1","5001","abc"] {assert!(parse(["--dwell-ms",arg].map(String::from)).is_err());}
        assert!(parse(["--dwell-ms"].map(String::from)).is_err());
    }
    #[test]fn cli(){let opt=parse(["--dry-run","--threshold","24","--inset-right","56"].map(String::from)).unwrap();assert_eq!(opt.action,Action::Run);assert!(opt.dry_run);assert!(!opt.allow_scratchpad_tile);assert!(parse(["--allow-scratchpad-tile"].map(String::from)).unwrap().allow_scratchpad_tile);assert_eq!(opt.threshold,24);assert_eq!(opt.inset[2],56);assert!(parse(["--bogus"].map(String::from)).is_err());assert!(parse(["--device"].map(String::from)).is_err());}
}
