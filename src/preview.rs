//! Passive, non-interactive Wayland layer-shell preview. No toolkit or GPU.
use crate::geometry::Rect;
use std::{collections::HashMap, fs::File, io::{self,Write}, os::fd::{AsFd,FromRawFd}};
use wayland_client::{Connection, EventQueue, Dispatch, QueueHandle, delegate_noop,
    globals::{registry_queue_init, GlobalList, GlobalListContents}, protocol::{wl_registry,wl_output,wl_compositor,wl_shm,wl_shm_pool,wl_buffer,wl_surface,wl_region}};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1 as shell,zwlr_layer_surface_v1 as layer};

#[derive(Default)]
struct State { names:HashMap<u32,String>, configured:Option<(u32,u32)>, closed:bool, generation:u64 }
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self,_:&wl_registry::WlRegistry,_:wl_registry::Event,_:&GlobalListContents,_:&Connection,_:&QueueHandle<Self>){}
}
impl Dispatch<wl_output::WlOutput,u32> for State {
    fn event(s:&mut Self,_:&wl_output::WlOutput,event:wl_output::Event,id:&u32,_:&Connection,_:&QueueHandle<Self>){
        if let wl_output::Event::Name{name}=event {s.names.insert(*id,name);}
    }
}
impl Dispatch<layer::ZwlrLayerSurfaceV1,u64> for State {
    fn event(s:&mut Self,p:&layer::ZwlrLayerSurfaceV1,event:layer::Event,generation:&u64,_:&Connection,_:&QueueHandle<Self>){
        if *generation!=s.generation{return;}
        match event {
            layer::Event::Configure{serial,width,height}=>{p.ack_configure(serial);s.configured=Some((width,height));},
            layer::Event::Closed=>s.closed=true,
            _=>{},
        }
    }
}
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore shell::ZwlrLayerShellV1);
fn err(e:impl std::fmt::Display)->io::Error {io::Error::other(e.to_string())}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Spec {pub output:String,pub output_rect:Rect,pub rect:Rect,pub tile:bool}

pub struct Preview {
    connection:Connection,
    layer:layer::ZwlrLayerSurfaceV1,
    surface:wl_surface::WlSurface,
    buffer:wl_buffer::WlBuffer,
    // Keep the output proxy and file alive until the overlay is hidden.
    output:wl_output::WlOutput,
    _file:File,
}
impl Drop for Preview {
    fn drop(&mut self){
        self.layer.destroy(); self.surface.destroy(); self.buffer.destroy(); self.output.release();
        let _=self.connection.flush();
    }
}
fn pixels(w:i32,h:i32,tile:bool)->io::Result<File>{
    let count=i64::from(w)*i64::from(h);
    if w<1||h<1||count>16_777_216{return Err(err("preview size exceeds 64 MiB limit"));}
    // Premultiplied ARGB8888. Blue for snap, green for a tiling action.
    let fill:u32=if tile{0x401b3924}else{0x401a2940};
    let border:u32=if tile{0xd050b878}else{0xd0538bd0};
    let fd=unsafe{libc::memfd_create(c"swaysnap-preview".as_ptr(),libc::MFD_CLOEXEC)};
    if fd<0{return Err(io::Error::last_os_error());}
    let mut file=unsafe{File::from_raw_fd(fd)};
    let mut row=vec![0u8;w as usize*4];
    for y in 0..h {
        for x in 0..w {
            let c=if x<3||x>=w-3||y<3||y>=h-3{border}else{fill};
            row[x as usize*4..x as usize*4+4].copy_from_slice(&c.to_ne_bytes());
        }
        file.write_all(&row)?;
    }
    Ok(file)
}
// Reuse the connection, registry, queue and globals within one drag. Each
// zone gets its own surface and buffer; no stale buffer is modified in place.
pub struct Session {
    connection:Connection,
    globals:GlobalList,
    queue:EventQueue<State>,
    state:State,
    compositor:wl_compositor::WlCompositor,
    shm:wl_shm::WlShm,
    manager:shell::ZwlrLayerShellV1,
}
impl Session {
    pub fn new()->io::Result<Self>{
        let connection=Connection::connect_to_env().map_err(err)?;
        let (globals,queue)=registry_queue_init::<State>(&connection).map_err(err)?;
        let q=queue.handle();
        let compositor=globals.bind(&q,1..=4,()).map_err(err)?;
        let shm=globals.bind(&q,1..=1,()).map_err(err)?;
        let manager=globals.bind(&q,1..=1,()).map_err(err)?;
        Ok(Self{connection,globals,queue,state:State::default(),compositor,shm,manager})
    }
    pub fn show(&mut self,spec:&Spec)->io::Result<Preview>{
        let r=spec.rect;let o=spec.output_rect;
        let x=r.x-o.x;let y=r.y-o.y;
        if x<0||y<0||r.right()>o.right()||r.bottom()>o.bottom(){return Err(err("preview rectangle outside output"));}
        let q=self.queue.handle();
        // Process registry changes and old surface events before binding outputs.
        self.state.generation+=1;
        self.queue.roundtrip(&mut self.state).map_err(err)?;
        self.state.configured=None;self.state.closed=false;self.state.names.clear();
        let generation=self.state.generation;
        let globals=&self.globals;
        let outputs:Vec<_>=globals.contents().clone_list().into_iter().filter(|g|g.interface=="wl_output"&&g.version>=4)
            .map(|g| (g.name,globals.registry().bind::<wl_output::WlOutput,_,_>(g.name,4,&q,g.name))).collect();
        self.queue.roundtrip(&mut self.state).map_err(err)?;
        let mut output=None;
        for (id,o) in outputs {
            if output.is_none() && self.state.names.get(&id)==Some(&spec.output){output=Some(o);}else{o.release();}
        }
        let output=output.ok_or_else(||err("matching wl_output v4 unavailable"))?;
        let surface=self.compositor.create_surface(&q,());
        let region=self.compositor.create_region(&q,());
        surface.set_input_region(Some(&region));region.destroy();
        let layer=self.manager.get_layer_surface(&surface,Some(&output),shell::Layer::Overlay,"swaysnap-preview".into(),&q,generation);
        layer.set_keyboard_interactivity(layer::KeyboardInteractivity::None);
        layer.set_anchor(layer::Anchor::Top|layer::Anchor::Left);
        layer.set_exclusive_zone(-1);
        layer.set_margin(y,0,0,x);
        layer.set_size(r.w as u32,r.h as u32);
        surface.commit();
        // First commit is bufferless; wait for configure before attaching pixels.
        self.queue.roundtrip(&mut self.state).map_err(err)?;
        if self.state.configured.is_none()&&!self.state.closed{self.queue.roundtrip(&mut self.state).map_err(err)?;}
        if self.state.closed{return Err(err("preview surface closed"));}
        let (cw,ch)=self.state.configured.ok_or_else(||err("no layer-shell configure received"))?;
        if (cw!=0&&cw!=r.w as u32)||(ch!=0&&ch!=r.h as u32){return Err(err("compositor changed preview size"));}
        let file=pixels(r.w,r.h,spec.tile)?;
        let size=i32::try_from(i64::from(r.w)*i64::from(r.h)*4).map_err(err)?;
        let pool=self.shm.create_pool(file.as_fd(),size,&q,());
        let buffer=pool.create_buffer(0,r.w,r.h,r.w*4,wl_shm::Format::Argb8888,&q,());
        pool.destroy();
        surface.attach(Some(&buffer),0,0);surface.damage(0,0,r.w,r.h);surface.commit();
        self.queue.roundtrip(&mut self.state).map_err(err)?;
        if self.state.closed{return Err(err("preview surface closed"));}
        Ok(Preview{connection:self.connection.clone(),layer,surface,buffer,output,_file:file})
    }
}
