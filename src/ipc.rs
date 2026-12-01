use crate::geometry::Rect;
use serde_json::Value;
use std::{env, io::{self, Read, Write}, os::unix::net::UnixStream, time::Duration};

const MAGIC: &[u8;6] = b"i3-ipc";
fn bad(msg: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData,msg) }
fn request(kind: u32, body: &str) -> io::Result<Value> {
    let path = env::var_os("SWAYSOCK").ok_or_else(|| io::Error::other("SWAYSOCK is not set; run inside Sway"))?;
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    let len=u32::try_from(body.len()).map_err(|_|bad("IPC request too long"))?;
    s.write_all(MAGIC)?;
    s.write_all(&len.to_ne_bytes())?;
    s.write_all(&kind.to_ne_bytes())?;
    s.write_all(body.as_bytes())?;
    let mut header=[0u8;14];
    s.read_exact(&mut header)?;
    if &header[..6]!=MAGIC { return Err(bad("invalid IPC magic")); }
    let len=u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
    let response=u32::from_ne_bytes(header[10..14].try_into().unwrap());
    if response!=kind || len>32*1024*1024 { return Err(bad("unexpected IPC reply")); }
    let mut bytes=vec![0;len];
    s.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Window { pub id:u64, pub rect:Rect, pub area:Rect, pub workspace:u64, pub focused:bool, pub output:String, pub output_rect:Rect, pub scratchpad:bool }
fn arr(v:&Value) -> impl Iterator<Item=&Value> { v.as_array().into_iter().flatten() }
fn collect(tree:&Value) -> Vec<Window> {
    let mut result=Vec::new();
    for output in arr(&tree["nodes"]) {
        if output["type"]!="output" || output["name"]=="__i3" || output["active"].as_bool()==Some(false) { continue; }
        let Some(current)=output["current_workspace"].as_str() else {continue};
        let (Some(output_name),Some(output_rect))=(output["name"].as_str(),Rect::from_json(&output["rect"])) else {continue};
        for ws in arr(&output["nodes"]) {
            if ws["type"]!="workspace" || ws["name"]=="__i3_scratch" || ws["name"].as_str()!=Some(current) {continue;}
            let (Some(area),Some(workspace))=(Rect::from_json(&ws["rect"]),ws["id"].as_u64()) else {continue};
            for node in arr(&ws["floating_nodes"]) {
                // Only top-level individual windows; skip groups, fullscreen and sticky windows.
                if node["type"]!="floating_con" || node["fullscreen_mode"].as_i64().unwrap_or(0)!=0
                    || node["sticky"].as_bool().unwrap_or(false)
                    || arr(&node["nodes"]).next().is_some() || arr(&node["floating_nodes"]).next().is_some()
                    || node["visible"].as_bool()==Some(false) {continue;}
                let (Some(id),Some(rect))=(node["id"].as_u64(),Rect::from_json(&node["rect"])) else {continue};
                result.push(Window{id,rect,area,workspace,focused:node["focused"].as_bool().unwrap_or(false),output:output_name.to_owned(),output_rect,scratchpad:node["scratchpad_state"].as_str().is_some_and(|s|s!="none")});
            }
        }
    }
    result
}
pub fn snapshot() -> io::Result<Vec<Window>> { Ok(collect(&request(4,"" )?)) }
pub fn command(id:u64, rect:Option<Rect>) -> io::Result<()> {
    let cmd=match rect {
        Some(r)=>format!("[con_id={id} floating] resize set width {} px height {} px, move absolute position {} px {} px",r.w,r.h,r.x,r.y),
        None=>format!("[con_id={id} floating] floating disable"),
    };
    let result=request(0,&cmd)?;
    let replies=result.as_array().ok_or_else(||bad("invalid command reply"))?;
    if replies.is_empty() || replies.iter().any(|r|r["success"].as_bool()!=Some(true)) {
        return Err(io::Error::other(format!("Sway rejected command: {result}")));
    }
    Ok(())
}

// The same visible focused container must exist at press and release. A
// size change on another output is allowed (e.g. terminal cell rounding).
// On the same output, reject resize-only or mixed move/resize gestures.
pub fn moved<'a>(before:&'a [Window],after:&'a [Window]) -> Result<(&'a Window,&'a Window), &'static str> {
    let mut candidates=after.iter().filter_map(|a| {
        let b=before.iter().find(|b|b.id==a.id)?;
        (b.rect!=a.rect || b.output!=a.output).then_some((b,a))
    });
    let (old,new)=candidates.next().ok_or("no tracked window changed geometry")?;
    if candidates.next().is_some() {return Err("multiple windows changed geometry");}
    if !new.focused {return Err("moved window is not focused");}
    if (old.rect.x-new.rect.x).abs().max((old.rect.y-new.rect.y).abs())<12 {return Err("no substantial position change");}
    if old.output==new.output && (old.rect.w!=new.rect.w || old.rect.h!=new.rect.h) {return Err("size changed on the same output (possible resize)");}
    Ok((old,new))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn visible_floating_only() {
        let win=|id,focused|json!({"id":id,"type":"floating_con","focused":focused,"rect":{"x":10,"y":20,"width":300,"height":400}});
        let tree=json!({"nodes":[{"type":"output","name":"eDP-1","rect":{"x":0,"y":0,"width":1000,"height":800},"active":true,"current_workspace":"1","nodes":[
            {"type":"workspace","id":1,"name":"1","rect":{"x":0,"y":0,"width":1000,"height":800},"floating_nodes":[win(10,true)]},
            {"type":"workspace","id":2,"name":"2","rect":{"x":0,"y":0,"width":1000,"height":800},"floating_nodes":[win(11,false)]}
        ]}]});
        let list=collect(&tree);
        assert_eq!(list.len(),1); assert_eq!(list[0].id,10); assert!(list[0].focused);
    }
    #[test] fn move_candidate() {
        let r=Rect{x:10,y:20,w:300,h:400};
        let a=Window{id:1,rect:r,area:r,workspace:2,focused:true,output:"eDP-1".into(),output_rect:r,scratchpad:false};
        let b=Window{rect:Rect{x:40,..r},..a.clone()};
        assert!(moved(&[a.clone()],&[b.clone()]).is_ok());
        assert!(moved(&[a.clone()],&[a.clone()]).is_err());
        assert!(moved(&[a.clone()],&[Window{focused:false,..b.clone()}]).is_err());
        assert!(moved(&[a.clone()],&[Window{rect:Rect{w:301,..b.rect},..b.clone()}]).is_err());
        assert!(moved(&[a],&[Window{output:"DP-6".into(),rect:Rect{w:301,..b.rect},..b}]).is_ok());
    }
    #[test] fn visible_scratchpad_and_two_outputs() {
        let rect=|x,y,w,h|json!({"x":x,"y":y,"width":w,"height":h});
        let win=|id,visible,state|json!({"id":id,"type":"floating_con","focused":id==33,"visible":visible,"scratchpad_state":state,"rect":rect(847,512,696,464)});
        let tree=json!({"nodes":[
          {"type":"output","name":"__i3","current_workspace":"__i3_scratch","rect":rect(0,0,1920,1200),"nodes":[{"type":"workspace","id":9,"name":"__i3_scratch","rect":rect(0,0,1920,1200),"floating_nodes":[win(99,true,"fresh")]}]},
          {"type":"output","name":"DP-6","current_workspace":"1","rect":rect(0,0,1920,1200),"nodes":[{"type":"workspace","id":49,"name":"1","rect":rect(0,0,1920,1200),"floating_nodes":[win(60,true,"none"),win(33,true,"fresh"),win(70,false,"changed")]}]},
          {"type":"output","name":"eDP-1","current_workspace":"2","rect":rect(0,1200,1920,1080),"nodes":[{"type":"workspace","id":19,"name":"2","rect":rect(0,1200,1920,1080),"floating_nodes":[]}]}
        ]});
        let windows=collect(&tree);
        assert_eq!(windows.len(),2);
        let foot=windows.iter().find(|w|w.id==33).unwrap();
        assert!(foot.scratchpad && foot.focused);
        assert_eq!(foot.output,"DP-6");
    }

}
