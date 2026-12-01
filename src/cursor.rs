//! Cursor-only capture metadata. Never allocate or request image frames.
use crate::geometry::Point;
use std::{collections::HashMap, io};
use wayland_client::{delegate_noop, globals::{registry_queue_init, GlobalListContents}, protocol::{wl_registry, wl_output, wl_seat, wl_pointer}, Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{ext_image_capture_source_v1 as source, ext_output_image_capture_source_manager_v1 as sources},
    image_copy_capture::v1::client::{ext_image_copy_capture_manager_v1 as capture, ext_image_copy_capture_cursor_session_v1 as cursor, ext_image_copy_capture_session_v1 as session},
};
fn err(e:impl std::fmt::Display)->io::Error {io::Error::other(e.to_string())}
#[derive(Clone,Debug)]
pub struct Position {pub output:String,pub x:i32,pub y:i32,pub width:i32,pub height:i32}
impl Position {
    pub fn logical(&self,area:crate::geometry::Rect)->Option<Point>{
        crate::geometry::logical_point(self.x,self.y,self.width,self.height,area)
    }
}
#[derive(Default)]
struct Output {name:String,mode:Option<(i32,i32)>,transform:Option<u32>,inside:bool,pos:Option<(i32,i32)>,stopped:bool}
impl Output {
    fn position(&self)->Option<Position>{
        if !self.inside || self.stopped || self.name.is_empty(){return None;}
        let (mut width,mut height)=self.mode?;
        if self.transform? % 2 == 1 {std::mem::swap(&mut width,&mut height);}
        let (x,y)=self.pos?;
        // The cursor image can overlap another monitor while its hotspot is
        // outside it. Allow only a one-coordinate rounding at the far edge.
        if width<=0 || height<=0 || x<0 || y<0 || x>width || y>height {return None;}
        Some(Position{output:self.name.clone(),x,y,width,height})
    }
}
#[derive(Default)]
struct Seat {name:String,pointer:bool}
#[derive(Default)]
struct State {outputs:HashMap<u32,Output>,seats:HashMap<u32,Seat>}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(s:&mut Self,_:&wl_registry::WlRegistry,e:wl_registry::Event,_:&GlobalListContents,_:&Connection,_:&QueueHandle<Self>){
        if let wl_registry::Event::GlobalRemove{name}=e {s.outputs.remove(&name);s.seats.remove(&name);}
    }
}
impl Dispatch<wl_output::WlOutput,u32> for State {
    fn event(s:&mut Self,_:&wl_output::WlOutput,e:wl_output::Event,id:&u32,_:&Connection,_:&QueueHandle<Self>){
        let Some(out)=s.outputs.get_mut(id) else{return;};
        match e {
            wl_output::Event::Name{name}=>out.name=name,
            wl_output::Event::Mode{flags:WEnum::Value(flags),width,height,..} if flags.contains(wl_output::Mode::Current)=>out.mode=Some((width,height)),
            wl_output::Event::Geometry{transform:WEnum::Value(t),..}=>out.transform=Some(t as u32),
            _=>{},
        }
    }
}
impl Dispatch<wl_seat::WlSeat,u32> for State {
    fn event(s:&mut Self,_:&wl_seat::WlSeat,e:wl_seat::Event,id:&u32,_:&Connection,_:&QueueHandle<Self>){
        let Some(seat)=s.seats.get_mut(id) else{return;};
        match e {
            wl_seat::Event::Name{name}=>seat.name=name,
            wl_seat::Event::Capabilities{capabilities:WEnum::Value(c)}=>seat.pointer=c.contains(wl_seat::Capability::Pointer),
            _=>{},
        }
    }
}
impl Dispatch<cursor::ExtImageCopyCaptureCursorSessionV1,u32> for State {
    fn event(s:&mut Self,_:&cursor::ExtImageCopyCaptureCursorSessionV1,e:cursor::Event,id:&u32,_:&Connection,_:&QueueHandle<Self>){
        let Some(out)=s.outputs.get_mut(id) else{return;};
        match e {
            cursor::Event::Enter=>{out.inside=true;out.pos=None;},
            cursor::Event::Leave=>{out.inside=false;out.pos=None;},
            cursor::Event::Position{x,y}=>{if out.inside {out.pos=Some((x,y));}},
            _=>{},
        }
    }
}
impl Dispatch<session::ExtImageCopyCaptureSessionV1,u32> for State {
    fn event(s:&mut Self,_:&session::ExtImageCopyCaptureSessionV1,e:session::Event,id:&u32,_:&Connection,_:&QueueHandle<Self>){
        if let session::Event::Stopped=e {if let Some(out)=s.outputs.get_mut(id){out.stopped=true;out.pos=None;}}
    }
}
delegate_noop!(State: ignore wl_pointer::WlPointer);
delegate_noop!(State: ignore sources::ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ignore source::ExtImageCaptureSourceV1);
delegate_noop!(State: ignore capture::ExtImageCopyCaptureManagerV1);
struct Tracker {
    queue:EventQueue<State>, state:State, seat_id:u32,
    _connection:Connection, _pointer:wl_pointer::WlPointer,
    _sessions:Vec<(source::ExtImageCaptureSourceV1,cursor::ExtImageCopyCaptureCursorSessionV1,session::ExtImageCopyCaptureSessionV1)>,
}
impl Tracker {
    fn new()->io::Result<Self>{
        let conn=Connection::connect_to_env().map_err(err)?;
        let (globals,mut queue)=registry_queue_init::<State>(&conn).map_err(err)?;
        let q=queue.handle();let mut state=State::default();
        let manager:capture::ExtImageCopyCaptureManagerV1=globals.bind(&q,1..=1,()).map_err(|e|err(format!("Sway 1.11+ with cursor capture required: {e}")))?;
        let sources:sources::ExtOutputImageCaptureSourceManagerV1=globals.bind(&q,1..=1,()).map_err(err)?;
        let mut outputs=Vec::new();let mut seats=Vec::new();
        for g in globals.contents().clone_list(){
            if g.interface=="wl_output" && g.version>=4 {
                state.outputs.insert(g.name,Output::default());
                outputs.push((g.name,globals.registry().bind::<wl_output::WlOutput,_,_>(g.name,4,&q,g.name)));
            } else if g.interface=="wl_seat" && g.version>=2 {
                state.seats.insert(g.name,Seat::default());
                seats.push((g.name,globals.registry().bind::<wl_seat::WlSeat,_,_>(g.name,g.version.min(7),&q,g.name)));
            }
        }
        queue.roundtrip(&mut state).map_err(err)?;
        let (seat_id,seat)=seats.into_iter().find(|(id,_)|state.seats.get(id).is_some_and(|s|s.name=="seat0" && s.pointer)).ok_or_else(||err("seat0 has no Wayland pointer"))?;
        if outputs.is_empty(){return Err(err("no named wl_output v4"));}
        let pointer=seat.get_pointer(&q,());let mut sessions=Vec::new();
        for (id,out) in outputs {
            if !state.outputs.contains_key(&id){continue;}
            let src=sources.create_source(&out,&q,());
            let cur=manager.create_pointer_cursor_session(&src,&pointer,&q,id);
            let cap=cur.get_capture_session(&q,id);
            sessions.push((src,cur,cap));
        }
        queue.roundtrip(&mut state).map_err(err)?;
        if sessions.is_empty() || !state.outputs.values().any(|o|!o.stopped && o.mode.is_some() && o.transform.is_some() && !o.name.is_empty()) {return Err(err("no usable cursor capture output"));}
        Ok(Self{queue,state,seat_id,_connection:conn,_pointer:pointer,_sessions:sessions})
    }
    fn sample(&mut self)->io::Result<Option<Position>>{
        self.queue.roundtrip(&mut self.state).map_err(err)?;
        if !self.state.seats.get(&self.seat_id).is_some_and(|s|s.pointer){return Ok(None);}
        let mut inside=self.state.outputs.values().filter_map(Output::position).collect::<Vec<_>>();
        // Prefer a strictly inside hotspot over a rounded boundary coordinate.
        if inside.iter().any(|p|p.x<p.width && p.y<p.height){inside.retain(|p|p.x<p.width && p.y<p.height);}
        Ok(if inside.len()==1{inside.pop()}else{None})
    }
}
#[derive(Default)]
pub struct Cursor {tracker:Option<Tracker>}
impl Cursor {
    pub fn check()->io::Result<()>{
        #[cfg(feature="mock-cursor")]
        if std::env::var_os("SWAYSNAP_TEST_CURSOR").is_some(){return Ok(());}
        Tracker::new().map(|_|())
    }
    pub fn sample(&mut self)->io::Result<Option<Position>>{
        // Explicitly compiled only into the separate integration-test binary.
        #[cfg(feature="mock-cursor")]
        if let Some(path)=std::env::var_os("SWAYSNAP_TEST_CURSOR"){
            let data=std::fs::read_to_string(path)?;
            let mut f=data.split_whitespace();let Some(output)=f.next() else{return Ok(None);};
            let mut n=||f.next().and_then(|v|v.parse::<i32>().ok()).ok_or_else(||err("bad test cursor"));
            return Ok(Some(Position{output:output.into(),x:n()?,y:n()?,width:n()?,height:n()?}));
        }
        if self.tracker.is_none(){self.tracker=Some(Tracker::new()?);}
        let result=self.tracker.as_mut().unwrap().sample();
        if result.is_err(){self.tracker=None;}
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn overlapping_cursor_image_is_not_a_hotspot(){
        let mut o=Output{name:"DP-6".into(),mode:Some((1680,1050)),transform:Some(0),inside:true,pos:Some((1,-1)),stopped:false};
        assert!(o.position().is_none());o.pos=Some((1680,500));assert!(o.position().is_some());
        o.stopped=true;assert!(o.position().is_none());
    }
    #[test]fn rotated_output_uses_transformed_size(){
        let o=Output{name:"DP-6".into(),mode:Some((1680,1050)),transform:Some(1),inside:true,pos:Some((1049,1679)),stopped:false};
        let p=o.position().unwrap();assert_eq!((p.width,p.height),(1050,1680));
    }
}
