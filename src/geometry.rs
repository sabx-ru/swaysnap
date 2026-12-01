#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
impl Rect {
    pub fn right(self) -> i32 { self.x + self.w }
    pub fn bottom(self) -> i32 { self.y + self.h }
    pub fn inset(self, l: i32, t: i32, r: i32, b: i32) -> Option<Self> {
        let out = Self { x: self.x + l, y: self.y + t, w: self.w-l-r, h: self.h-t-b };
        (out.w >= 100 && out.h >= 100).then_some(out)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone { Left, Right, Top, TopLeft, TopRight, BottomLeft, BottomRight }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {pub x:i32,pub y:i32}

// Position is already transformed by the compositor. Use the ratio of the
// current physical mode to the logical output rectangle, including fractional
// scale and rotation. A coordinate rounded to the far edge maps to its last pixel.
pub fn logical_point(x:i32,y:i32,w:i32,h:i32,area:Rect)->Option<Point>{
    if w<=0 || h<=0 || area.w<=0 || area.h<=0 || x<0 || y<0 || x>w || y>h{return None;}
    let convert=|v:i32,physical:i32,logical:i32| (i64::from(v)*i64::from(logical)/i64::from(physical)).min(i64::from(logical-1)) as i32;
    Some(Point{x:area.x+convert(x,w,area.w),y:area.y+convert(y,h,area.h)})
}

pub fn detect(p:Point,area:Rect,threshold:i32)->Option<Zone>{
    if p.x<area.x || p.x>=area.right() || p.y<area.y || p.y>=area.bottom(){return None;}
    let ldist=p.x-area.x;
    let rdist=area.right()-1-p.x;
    let left=ldist<threshold;
    let right=rdist<threshold;
    let upper=p.y<area.y+area.h/3;
    let lower=p.y>=area.y+area.h*2/3;
    if left || right {
        return Some(match (left && (!right || ldist<=rdist),upper,lower){
            (true,true,_)=>Zone::TopLeft,(true,_,true)=>Zone::BottomLeft,(true,_,_)=>Zone::Left,
            (false,true,_)=>Zone::TopRight,(false,_,true)=>Zone::BottomRight,(false,_,_)=>Zone::Right,
        });
    }
    if p.y-area.y<threshold {Some(Zone::Top)}else{None}
}

pub fn target(area: Rect, zone: Zone, gap: i32) -> Option<Rect> {
    let lw = (area.w-gap)/2;
    let rw = area.w-gap-lw;
    let th = (area.h-gap)/2;
    let bh = area.h-gap-th;
    let (x,w) = match zone {
        Zone::Left|Zone::TopLeft|Zone::BottomLeft => (area.x,lw),
        Zone::Right|Zone::TopRight|Zone::BottomRight => (area.x+lw+gap,rw),
        Zone::Top => (area.x,area.w),
    };
    let (y,h) = match zone {
        Zone::TopLeft|Zone::TopRight => (area.y,th),
        Zone::BottomLeft|Zone::BottomRight => (area.y+th+gap,bh),
        _ => (area.y,area.h),
    };
    (w >= 100 && h >= 100).then_some(Rect { x,y,w,h })
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Rect = Rect{x:0,y:0,w:1920,h:1080};
    fn at(x:i32,y:i32)->Option<Zone>{detect(Point{x,y},A,5)}
    #[test] fn edges_and_corners(){
        for (x,y,z) in [(0,0,Zone::TopLeft),(0,540,Zone::Left),(0,1079,Zone::BottomLeft),(1919,0,Zone::TopRight),(1919,540,Zone::Right),(1919,1079,Zone::BottomRight),(960,0,Zone::Top)]{assert_eq!(at(x,y),Some(z));}
        assert_eq!(at(960,1079),None);
    }
    #[test] fn exact_threshold(){
        assert_eq!(at(4,540),Some(Zone::Left));assert_eq!(at(5,540),None);
        assert_eq!(at(1915,540),Some(Zone::Right));assert_eq!(at(1914,540),None);
        assert_eq!(at(960,4),Some(Zone::Top));assert_eq!(at(960,5),None);
        assert_eq!(detect(Point{x:0,y:540},A,1),Some(Zone::Left));
        assert_eq!(detect(Point{x:1,y:540},A,1),None);
    }
    #[test] fn side_zone_changes_during_drag(){
        assert_eq!(at(0,359),Some(Zone::TopLeft));assert_eq!(at(0,360),Some(Zone::Left));assert_eq!(at(0,720),Some(Zone::BottomLeft));assert_eq!(at(960,540),None);
    }
    #[test] fn outside_output_rejected(){for (x,y) in [(-1,540),(1920,540),(0,-1),(0,1080)]{assert_eq!(at(x,y),None);}}
    #[test] fn fractional_scale_and_negative_origin(){
        let a=Rect{x:-1920,y:1200,w:1920,h:1200};
        assert_eq!(logical_point(0,525,1680,1050,a),Some(Point{x:-1920,y:1800}));
        assert_eq!(logical_point(1680,1050,1680,1050,a),Some(Point{x:-1,y:2399}));
        assert_eq!(logical_point(4,525,1680,1050,a).and_then(|p|detect(p,a,5)),Some(Zone::Left));
        assert_eq!(logical_point(5,525,1680,1050,a).and_then(|p|detect(p,a,5)),None);
        assert_eq!(logical_point(1681,525,1680,1050,a),None);
    }
    #[test] fn negative_output_and_odd_dimensions(){
        let a=Rect{x:-1921,y:20,w:1921,h:1001};let l=target(a,Zone::Left,9).unwrap();let r=target(a,Zone::Right,9).unwrap();assert_eq!(l.right()+9,r.x);assert_eq!(r.right(),0);assert_eq!(target(a,Zone::BottomRight,9).unwrap().bottom(),1021);
    }
    #[test] fn margins_and_small_area(){
        assert_eq!(A.inset(56,8,8,8).unwrap(),Rect{x:56,y:8,w:1856,h:1064});assert_eq!(A.inset(1000,0,1000,0),None);assert_eq!(target(Rect{x:0,y:0,w:150,h:300},Zone::Left,0),None);
    }
}
