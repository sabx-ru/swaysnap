use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
impl Rect {
    pub fn from_json(v: &Value) -> Option<Self> {
        let n = |key: &str| i32::try_from(v.get(key)?.as_i64()?).ok();
        let r = Self { x: n("x")?, y: n("y")?, w: n("width")?, h: n("height")? };
        // Bound compositor coordinates and dimensions before doing arithmetic.
        (r.x.abs_diff(0) <= 1_000_000 && r.y.abs_diff(0) <= 1_000_000
            && (1..=100_000).contains(&r.w) && (1..=100_000).contains(&r.h)).then_some(r)
    }
    pub fn right(self) -> i32 { self.x + self.w }
    pub fn bottom(self) -> i32 { self.y + self.h }
    pub fn inset(self, l: i32, t: i32, r: i32, b: i32) -> Option<Self> {
        let out = Self { x: self.x + l, y: self.y + t, w: self.w-l-r, h: self.h-t-b };
        (out.w >= 100 && out.h >= 100).then_some(out)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone { Left, Right, Top, TopLeft, TopRight, BottomLeft, BottomRight }

pub fn detect(before: Rect, after: Rect, area: Rect, threshold: i32) -> Option<Zone> {
    // Resize validation happens in ipc::moved, which knows the output.
    let dx = after.x-before.x;
    let dy = after.y-before.y;
    if dx.abs().max(dy.abs()) < 12 { return None; }
    // A window can travel along an edge without changing horizontal position.
    // Its vertical midpoint approximates the pointer (global pointer position
    // is not available via ordinary Sway IPC). Divide the side into thirds.
    // Signed distances: a window that crosses the edge must still qualify.
    // Do not activate an output when the window is entirely outside it.
    if after.right()<=area.x || after.x>=area.right() || after.bottom()<=area.y || after.y>=area.bottom() {return None;}
    let ldist = after.x-area.x;
    let rdist = area.right()-after.right();
    let left = ldist <= threshold;
    let right = rdist <= threshold;
    let center_y = after.y + after.h/2;
    let upper = center_y < area.y + area.h/3;
    let lower = center_y >= area.y + area.h*2/3;
    if left || right {
        return Some(match (left && (!right || ldist <= rdist),upper,lower) {
            (true,true,_)=>Zone::TopLeft,
            (true,_,true)=>Zone::BottomLeft,
            (true,_,_)=>Zone::Left,
            (false,true,_)=>Zone::TopRight,
            (false,_,true)=>Zone::BottomRight,
            (false,_,_)=>Zone::Right,
        });
    }
    if after.y-area.y <= threshold { Some(Zone::Top) } else { None }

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
    const W: Rect = Rect{x:600,y:300,w:500,h:400};
    #[test] fn edges_and_corners() {
        assert_eq!(detect(W,Rect{x:8,..W},A,20),Some(Zone::Left));
        assert_eq!(detect(W,Rect{x:1410,..W},A,20),Some(Zone::Right));
        assert_eq!(detect(W,Rect{y:10,..W},A,20),Some(Zone::Top));
        assert_eq!(detect(W,Rect{x:0,y:0,..W},A,20),Some(Zone::TopLeft));
        assert_eq!(detect(W,Rect{x:1420,y:680,..W},A,20),Some(Zone::BottomRight));
        assert_eq!(detect(W,Rect{x:8,y:100,..W},A,20),Some(Zone::TopLeft));
        assert_eq!(detect(W,Rect{x:8,y:550,..W},A,20),Some(Zone::BottomLeft));
        assert_eq!(detect(W,Rect{x:1410,y:100,..W},A,20),Some(Zone::TopRight));
        assert_eq!(detect(Rect{x:0,..W},Rect{x:0,y:500,..W},A,20),Some(Zone::Left));
        assert_eq!(detect(W,Rect{y:680,..W},A,20),None);
    }
    #[test] fn side_zone_changes_during_drag() {
        assert_eq!(detect(W,Rect{x:0,y:100,..W},A,20),Some(Zone::TopLeft));
        assert_eq!(detect(W,Rect{x:0,y:340,..W},A,20),Some(Zone::Left));
        assert_eq!(detect(W,Rect{x:0,y:650,..W},A,20),Some(Zone::BottomLeft));
        assert_eq!(detect(W,Rect{x:600,y:340,..W},A,20),None);
        assert_eq!(detect(W,Rect{x:600,y:0,..W},A,20),Some(Zone::Top));
        assert_eq!(detect(W,Rect{x:1410,y:650,..W},A,20),Some(Zone::BottomRight));
    }
    #[test] fn no_snap_on_click_or_center() {
        assert_eq!(detect(W,W,A,20),None);
        // Resize rejection is covered by ipc::tests::move_candidate.
        assert_eq!(detect(W,Rect{x:700,..W},A,20),None);

    }
    #[test] fn negative_output_and_odd_dimensions() {
        let a=Rect{x:-1921,y:20,w:1921,h:1001};
        let l=target(a,Zone::Left,9).unwrap();
        let r=target(a,Zone::Right,9).unwrap();
        assert_eq!(l.right()+9,r.x);
        assert_eq!(r.right(),0);
        let b=target(a,Zone::BottomRight,9).unwrap();
        assert_eq!(b.bottom(),1021);
        assert_eq!(detect(Rect{x:-1400,..W},Rect{x:-1920,..W},a,20),Some(Zone::Left));
    }
    #[test] fn margins_and_small_area() {
        assert_eq!(A.inset(56,8,8,8).unwrap(),Rect{x:56,y:8,w:1856,h:1064});
        assert_eq!(A.inset(1000,0,1000,0),None);
        assert_eq!(target(Rect{x:0,y:0,w:150,h:300},Zone::Left,0),None);
    }
    #[test] fn crossing_edges_and_monitor_change() {
        let old=Rect{x:865,y:552,w:696,h:464};
        let ext=Rect{x:0,y:0,w:1920,h:1200};
        let laptop=Rect{x:0,y:1200,w:1920,h:1080};
        assert_eq!(detect(old,Rect{x:1583,y:570,..old},ext,20),Some(Zone::BottomRight));
        assert_eq!(detect(old,Rect{x:1591,y:1663,w:696,h:493},laptop,20),Some(Zone::Right));
        assert_eq!(detect(old,Rect{x:-350,y:450,..old},ext,20),Some(Zone::Left));
        assert_eq!(detect(old,Rect{x:600,y:-200,..old},ext,20),Some(Zone::Top));
        assert_eq!(detect(old,Rect{x:2500,..old},ext,20),None);
    }

}
