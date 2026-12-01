use crate::geometry::Rect;
use serde_json::Value;
use std::{env, io::{self, Read, Write}, os::unix::net::UnixStream, time::Duration};

const MAGIC: &[u8;6] = b"i3-ipc";
fn bad(msg: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData,msg) }
// One request/reply stream, no subscriptions. A failed exchange invalidates
// framing. Retry only on the NEXT request, never replay a placement command.
#[derive(Default)]
pub struct Client { stream: Option<UnixStream>, bytes: Vec<u8> }
impl Client {
    fn connect(&mut self) -> io::Result<()> {
        if self.stream.is_none() {
            let path = env::var_os("SWAYSOCK").ok_or_else(|| io::Error::other("SWAYSOCK is not set; run inside Sway"))?;
            let s = UnixStream::connect(path)?;
            s.set_read_timeout(Some(Duration::from_secs(2)))?;
            s.set_write_timeout(Some(Duration::from_secs(2)))?;
            self.stream=Some(s);
        }
        Ok(())
    }
    fn exchange(&mut self, kind:u32, body:&str) -> io::Result<()> {
        self.connect()?;
        let s=self.stream.as_mut().unwrap();
        let len=u32::try_from(body.len()).map_err(|_|bad("IPC request too long"))?;
        let mut header=[0u8;14];
        header[..6].copy_from_slice(MAGIC);
        header[6..10].copy_from_slice(&len.to_ne_bytes());
        header[10..14].copy_from_slice(&kind.to_ne_bytes());
        s.write_all(&header)?;
        if !body.is_empty(){s.write_all(body.as_bytes())?;}
        s.read_exact(&mut header)?;
        if &header[..6]!=MAGIC {return Err(bad("invalid IPC magic"));}
        let len=u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
        let response=u32::from_ne_bytes(header[10..14].try_into().unwrap());
        if response!=kind || len>32*1024*1024 {return Err(bad("unexpected IPC reply"));}
        self.bytes.resize(len,0);
        s.read_exact(&mut self.bytes)?;
        Ok(())
    }
    fn request<T:serde::de::DeserializeOwned>(&mut self,kind:u32,body:&str)->io::Result<T>{
        let result=self.exchange(kind,body).and_then(|()|serde_json::from_slice(&self.bytes).map_err(io::Error::other));
        if result.is_err(){self.stream=None;}
        // Keep the usual small allocation, but do not pin a huge reply indefinitely.
        if self.bytes.capacity()>1024*1024 {self.bytes=Vec::new();}
        result
    }
    pub fn snapshot(&mut self)->io::Result<Vec<Window>> {
        let tree:Tree=self.request(4,"")?;
        Ok(collect(&tree))
    }
    pub fn command(&mut self,id:u64,rect:Option<Rect>)->io::Result<()> {
        let cmd=match rect {
            Some(r)=>format!("[con_id={id} floating] resize set width {} px height {} px, move absolute position {} px {} px",r.w,r.h,r.x,r.y),
            None=>format!("[con_id={id} floating] floating disable"),
        };
        let result:Value=self.request(0,&cmd)?;
        let replies=result.as_array().ok_or_else(||bad("invalid command reply"))?;
        if replies.is_empty() || replies.iter().any(|r|r["success"].as_bool()!=Some(true)) {
            return Err(io::Error::other(format!("Sway rejected command: {result}")));
        }
        Ok(())
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Window { pub id:u64, pub rect:Rect, pub area:Rect, pub workspace:u64, pub focused:bool, pub output:String, pub output_rect:Rect, pub scratchpad:bool }
// Deserialize only the fields and tree levels that affect placement. Serde
// skips unrelated attributes and the entire tiled subtree without building Values.
#[derive(serde::Deserialize,Default)]
#[serde(default)]
struct Tree { nodes:Vec<Output> }
#[derive(serde::Deserialize,Default)]
#[serde(default)]
struct Output { #[serde(rename="type")] kind:String, name:Option<String>, active:Option<bool>, current_workspace:Option<String>, rect:Option<RawRect>, nodes:Vec<Workspace> }
#[derive(serde::Deserialize,Default)]
#[serde(default)]
struct Workspace { #[serde(rename="type")] kind:String, name:Option<String>, id:Option<u64>, rect:Option<RawRect>, floating_nodes:Vec<Floating> }
#[derive(serde::Deserialize,Default)]
#[serde(default)]
struct Floating { #[serde(rename="type")] kind:String, id:Option<u64>, rect:Option<RawRect>, focused:Option<bool>, visible:Option<bool>, fullscreen_mode:Option<i64>, sticky:Option<bool>, scratchpad_state:Option<String>, nodes:Vec<serde::de::IgnoredAny>, floating_nodes:Vec<serde::de::IgnoredAny> }
#[derive(serde::Deserialize)]
struct RawRect { x:i32,y:i32,width:i32,height:i32 }
impl RawRect {
    fn valid(&self)->Option<Rect>{
        let r=Rect{x:self.x,y:self.y,w:self.width,h:self.height};
        (r.x.abs_diff(0)<=1_000_000 && r.y.abs_diff(0)<=1_000_000 && (1..=100_000).contains(&r.w) && (1..=100_000).contains(&r.h)).then_some(r)
    }
}
fn collect(tree:&Tree)->Vec<Window>{
    let mut result=Vec::new();
    for output in &tree.nodes {
        if output.kind!="output" || output.name.as_deref()==Some("__i3") || output.active==Some(false){continue;}
        let Some(current)=output.current_workspace.as_deref() else{continue};
        let (Some(name),Some(output_rect))=(output.name.as_deref(),output.rect.as_ref().and_then(RawRect::valid)) else{continue};
        for ws in &output.nodes {
            if ws.kind!="workspace" || ws.name.as_deref()==Some("__i3_scratch") || ws.name.as_deref()!=Some(current){continue;}
            let (Some(area),Some(workspace))=(ws.rect.as_ref().and_then(RawRect::valid),ws.id) else{continue};
            for node in &ws.floating_nodes {
                if node.kind!="floating_con" || node.fullscreen_mode.unwrap_or(0)!=0 || node.sticky.unwrap_or(false) || !node.nodes.is_empty() || !node.floating_nodes.is_empty() || node.visible==Some(false){continue;}
                let (Some(id),Some(rect))=(node.id,node.rect.as_ref().and_then(RawRect::valid)) else{continue};
                result.push(Window{id,rect,area,workspace,focused:node.focused.unwrap_or(false),output:name.to_owned(),output_rect,scratchpad:node.scratchpad_state.as_deref().is_some_and(|s|s!="none")});
            }
        }
    }
    result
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
        let list=collect(&serde_json::from_value(tree).unwrap());
        assert_eq!(list.len(),1); assert_eq!(list[0].id,10); assert!(list[0].focused);
    }
    #[test] fn selective_tree_skips_unrelated_and_ineligible_nodes() {
        let r=json!({"x":0,"y":0,"width":800,"height":600});
        let window=|id|json!({"id":id,"type":"floating_con","rect":r.clone()});
        let mut grouped=window(2);grouped["nodes"]=json!([{"type":"con","unrelated":[1,2,3]}]);
        let mut fullscreen=window(3);fullscreen["fullscreen_mode"]=json!(1);
        let mut sticky=window(4);sticky["sticky"]=json!(true);
        let mut invalid=window(5);invalid["rect"]["width"]=json!(0);
        let tree=json!({"nodes":[{"type":"output","name":"A","rect":r.clone(),"current_workspace":"1","nodes":[{"type":"workspace","name":"1","id":10,"rect":r.clone(),"nodes":[{"huge_unknown_subtree":[{"name":"ignored"}]}],"floating_nodes":[window(1),grouped,fullscreen,sticky,invalid]}]}]});
        let parsed:Tree=serde_json::from_slice(&serde_json::to_vec(&tree).unwrap()).unwrap();
        let windows=collect(&parsed);
        assert_eq!(windows.len(),1);assert_eq!(windows[0].id,1);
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
        let windows=collect(&serde_json::from_value(tree).unwrap());
        assert_eq!(windows.len(),2);
        let foot=windows.iter().find(|w|w.id==33).unwrap();
        assert!(foot.scratchpad && foot.focused);
        assert_eq!(foot.output,"DP-6");
    }

}
