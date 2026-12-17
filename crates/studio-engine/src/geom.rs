//! 미리보기 편집에 쓰는 셈: 붙이기(스냅), 회전, 크기 바꾸기, 보기 배율과 스크롤.
//!
//! libobs 를 부르지 않는 순수한 함수만 둔다. 그래야 엔진을 띄우지 않고도 시험할 수 있다.
//! 규칙은 OBS Studio 의 미리보기(`OBSBasicPreview`)와 같게 맞췄다.

use serde::{Deserialize, Serialize};

/// 반듯한 네모. 캔버스 좌표.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl Rect {
    /// 점들을 모두 감싸는 가장 작은 네모. 점이 없으면 `None`.
    pub fn around(points: &[(f32, f32)]) -> Option<Rect> {
        let (&(x, y), rest) = points.split_first()?;
        let mut out = Rect { l: x, t: y, r: x, b: y };
        for &(x, y) in rest {
            out.l = out.l.min(x);
            out.t = out.t.min(y);
            out.r = out.r.max(x);
            out.b = out.b.max(y);
        }
        Some(out)
    }

    pub fn union(self, other: Rect) -> Rect {
        Rect {
            l: self.l.min(other.l),
            t: self.t.min(other.t),
            r: self.r.max(other.r),
            b: self.b.max(other.b),
        }
    }

    pub fn cx(&self) -> f32 {
        (self.l + self.r) / 2.0
    }

    pub fn cy(&self) -> f32 {
        (self.t + self.b) / 2.0
    }

    /// 두 네모가 조금이라도 겹치는지. 끌어서 고르는 상자에 쓴다.
    pub fn touches(&self, other: &Rect) -> bool {
        self.l <= other.r && other.l <= self.r && self.t <= other.b && other.t <= self.b
    }

    /// 네 꼭짓점으로 된 네모(돌려놓은 것도 된다)와 겹치거나 닿는지.
    ///
    /// 돌려놓은 항목은 그것을 감싸는 반듯한 네모로 따지면 모서리 바깥의 빈 곳에서도 걸린다. 두 볼록 도형은
    /// 어느 변에 수직인 방향으로 비췄을 때 한 번이라도 떨어져 보이면 겹치지 않는다는 것으로 가린다.
    pub fn touches_quad(&self, quad: &[(f32, f32); 4]) -> bool {
        let own = [(self.l, self.t), (self.r, self.t), (self.r, self.b), (self.l, self.b)];
        let span = |points: &[(f32, f32); 4], axis: (f32, f32)| {
            points.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
                let d = p.0 * axis.0 + p.1 * axis.1;
                (lo.min(d), hi.max(d))
            })
        };
        let axes = [
            (1.0, 0.0),
            (0.0, 1.0),
            (quad[1].1 - quad[0].1, quad[0].0 - quad[1].0),
            (quad[3].1 - quad[0].1, quad[0].0 - quad[3].0),
        ];
        axes.iter().all(|&axis| {
            let (a, b) = (span(&own, axis), span(quad, axis));
            a.0 <= b.1 && b.0 <= a.1
        })
    }
}

/// 붙이기 설정. `distance` 는 캔버스 화소이고 0 이하면 붙이지 않는다.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SnapOpts {
    pub distance: f32,
    /// 화면 가장자리에.
    pub screen: bool,
    /// 다른 소스의 가장자리에.
    pub sources: bool,
    /// 화면의 가로·세로 가운데에.
    pub center: bool,
}

impl SnapOpts {
    pub fn off() -> Self {
        Self::default()
    }

    fn active(&self) -> bool {
        self.distance > 0.0 && self.distance.is_finite() && (self.screen || self.sources || self.center)
    }
}

/// 붙인 결과: 더 옮길 거리와 보여 줄 맞춤선 `(세로선인지, 캔버스 좌표)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snap {
    pub dx: f32,
    pub dy: f32,
    pub guides: Vec<(bool, f32)>,
}

/// `own` 값들 가운데 `targets` 에 가장 가까운 짝을 찾는다. `(옮길 거리, 붙는 자리)`.
fn nearest(own: &[f32], targets: &[f32], limit: f32, best: &mut Option<(f32, f32)>) {
    for &edge in own {
        for &target in targets {
            let gap = target - edge;
            if gap.abs() <= limit && best.is_none_or(|(g, _)| gap.abs() < g.abs()) {
                *best = Some((gap, target));
            }
        }
    }
}

/// 옮기는 네모 `own` 을 어디에 붙일지 구한다.
///
/// OBS 와 같다: 화면 가장자리에는 네모의 가장자리가, 화면 가운데에는 네모의 가운데가,
/// 다른 소스에는 가장자리끼리 붙는다.
pub fn snap_move(own: Rect, canvas: (f32, f32), others: &[Rect], opts: &SnapOpts) -> Snap {
    let mut out = Snap::default();
    if !opts.active() {
        return out;
    }
    let (cw, ch) = canvas;
    let (mut bx, mut by) = (None, None);
    if opts.screen {
        nearest(&[own.l, own.r], &[0.0, cw], opts.distance, &mut bx);
        nearest(&[own.t, own.b], &[0.0, ch], opts.distance, &mut by);
    }
    if opts.center {
        nearest(&[own.cx()], &[cw / 2.0], opts.distance, &mut bx);
        nearest(&[own.cy()], &[ch / 2.0], opts.distance, &mut by);
    }
    if opts.sources {
        for other in others {
            nearest(&[own.l, own.r], &[other.l, other.r], opts.distance, &mut bx);
            nearest(&[own.t, own.b], &[other.t, other.b], opts.distance, &mut by);
        }
    }
    if let Some((gap, at)) = bx {
        out.dx = gap;
        out.guides.push((true, at));
    }
    if let Some((gap, at)) = by {
        out.dy = gap;
        out.guides.push((false, at));
    }
    out
}

/// 크기를 바꾸느라 끌고 있는 점 하나를 붙인다. `axes` 는 그 손잡이가 움직이는 축(가로, 세로)이다.
pub fn snap_point(
    point: (f32, f32),
    axes: (bool, bool),
    canvas: (f32, f32),
    others: &[Rect],
    opts: &SnapOpts,
) -> Snap {
    let mut out = Snap::default();
    if !opts.active() {
        return out;
    }
    let (cw, ch) = canvas;
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    if opts.screen {
        xs.extend([0.0, cw]);
        ys.extend([0.0, ch]);
    }
    if opts.center {
        xs.push(cw / 2.0);
        ys.push(ch / 2.0);
    }
    if opts.sources {
        for other in others {
            xs.extend([other.l, other.r]);
            ys.extend([other.t, other.b]);
        }
    }
    let (mut bx, mut by) = (None, None);
    if axes.0 {
        nearest(&[point.0], &xs, opts.distance, &mut bx);
    }
    if axes.1 {
        nearest(&[point.1], &ys, opts.distance, &mut by);
    }
    if let Some((gap, at)) = bx {
        out.dx = gap;
        out.guides.push((true, at));
    }
    if let Some((gap, at)) = by {
        out.dy = gap;
        out.guides.push((false, at));
    }
    out
}

/// 두 각도(도)의 차이를 0~180 으로.
fn angle_gap(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// 회전 손잡이를 끌 때의 각도(도)를 다듬는다.
///
/// Shift 를 누르면 15도 단위로만 돈다. 아무것도 안 누르면 처음 각도와 45도 단위 근처(5도 안)에서
/// 달라붙고, Ctrl 을 누르면 달라붙지 않는다.
pub fn snap_rotation(angle: f32, start: f32, shift: bool, ctrl: bool) -> f32 {
    let angle = angle.rem_euclid(360.0);
    if shift {
        return ((angle / 15.0).round() * 15.0).rem_euclid(360.0);
    }
    if ctrl {
        return angle;
    }
    if angle_gap(angle, start) < 5.0 {
        return start.rem_euclid(360.0);
    }
    for step in 0..8 {
        let target = step as f32 * 45.0;
        if angle_gap(angle, target) < 5.0 {
            return target;
        }
    }
    angle
}

/// 가운데 `centre` 에서 마우스 `pointer` 를 본 방향을 항목의 회전 각도(도)로 바꾼다.
/// 손잡이는 네모의 위쪽 가운데에 있으므로 마우스가 바로 위에 있을 때가 0도다.
pub fn pointer_angle(centre: (f32, f32), pointer: (f32, f32)) -> f32 {
    ((pointer.1 - centre.1).atan2(pointer.0 - centre.0).to_degrees() + 90.0).rem_euclid(360.0)
}

/// 점 `p` 를 `centre` 둘레로 `degrees` 만큼 돌린다(화면 좌표라 시계 방향이 양수다).
pub fn rotate_about(p: (f32, f32), centre: (f32, f32), degrees: f32) -> (f32, f32) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (dx, dy) = (p.0 - centre.0, p.1 - centre.1);
    (centre.0 + dx * cos - dy * sin, centre.1 + dx * sin + dy * cos)
}

/// 손잡이를 끌었을 때의 새 너비와 높이.
///
/// `(w0, h0)` 는 지금 크기, `(along_u, along_v)` 는 맞은편 고정점에서 마우스까지를 네모의 가로·세로
/// 방향으로 잰 거리, `(sx, sy)` 는 손잡이가 고정점에서 뻗는 방향(-1, 0, 1)이다. `aspect`(너비÷높이)가
/// 있으면 모서리 손잡이에서 그 비율을 지킨다.
pub fn stretch(
    (w0, h0): (f32, f32),
    (along_u, along_v): (f32, f32),
    (sx, sy): (f32, f32),
    aspect: Option<f32>,
) -> (f32, f32) {
    const MIN: f32 = 8.0;
    let mut w1 = if sx != 0.0 { along_u * sx } else { w0 };
    let mut h1 = if sy != 0.0 { along_v * sy } else { h0 };
    w1 = w1.max(MIN);
    h1 = h1.max(MIN);
    if let Some(aspect) = aspect.filter(|a| a.is_finite() && *a > 0.0) {
        if sx != 0.0 && sy != 0.0 {
            // 더 많이 끈 쪽을 따른다.
            if w1 / aspect >= h1 {
                h1 = w1 / aspect;
            } else {
                w1 = h1 * aspect;
            }
        }
    }
    (w1, h1)
}

/// 미리보기를 보는 방식. `fixed` 가 아니면 창에 맞춘다.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSpec {
    pub fixed: bool,
    /// 캔버스 화소 하나가 화면의 몇 화소인지. `fixed` 일 때만 쓴다.
    pub zoom: f32,
    /// 가운데에서 밀어 둔 거리(화면 화소).
    pub sx: f32,
    pub sy: f32,
}

impl Default for ViewSpec {
    fn default() -> Self {
        Self { fixed: false, zoom: 1.0, sx: 0.0, sy: 0.0 }
    }
}

/// 캔버스가 미리보기 창의 어디에 얼마나 크게 그려지는지.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}

/// 가장 작은·큰 배율.
pub const ZOOM_MIN: f32 = 0.05;
pub const ZOOM_MAX: f32 = 16.0;

/// 창 크기 `win`(화면 화소)과 캔버스 크기에서 그릴 자리를 구한다. 화면(JS)도 같은 식을 쓴다.
pub fn view_of(win: (f32, f32), canvas: (f32, f32), spec: &ViewSpec) -> View {
    let fit = (win.0 / canvas.0).min(win.1 / canvas.1);
    let (scale, sx, sy) = if spec.fixed && spec.zoom.is_finite() && spec.zoom > 0.0 {
        (
            spec.zoom.clamp(ZOOM_MIN, ZOOM_MAX),
            if spec.sx.is_finite() { spec.sx } else { 0.0 },
            if spec.sy.is_finite() { spec.sy } else { 0.0 },
        )
    } else {
        (fit, 0.0, 0.0)
    };
    View {
        scale,
        x: (win.0 - canvas.0 * scale) / 2.0 + sx,
        y: (win.1 - canvas.1 * scale) / 2.0 + sy,
    }
}

/// 스크롤 표시의 막대: `(시작, 길이)`. 단위는 창의 화소다.
/// 내용이 창 안에 다 들어와 있으면 `None`(표시하지 않는다).
pub fn scroll_thumb(view: f32, content: f32, origin: f32) -> Option<(f32, f32)> {
    if view <= 0.0 || content <= 0.0 {
        return None;
    }
    let (lo, hi) = (origin.min(0.0), (origin + content).max(view));
    let total = hi - lo;
    if total <= view + 0.5 {
        return None;
    }
    Some(((0.0 - lo) / total * view, view / total * view))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: (f32, f32) = (1920.0, 1080.0);

    #[test]
    fn band_misses_the_empty_corner_of_a_turned_box() {
        // 가운데가 (100, 100) 이고 한 변이 141 쯤인 네모를 45도 돌린 것. 감싸는 네모는 (0,0)~(200,200) 이다.
        let diamond = [(100.0, 0.0), (200.0, 100.0), (100.0, 200.0), (0.0, 100.0)];
        let corner = Rect { l: 0.0, t: 0.0, r: 30.0, b: 30.0 };
        assert!(corner.touches(&Rect { l: 0.0, t: 0.0, r: 200.0, b: 200.0 }));
        assert!(!corner.touches_quad(&diamond));
        // 변에 걸치면 고른다.
        assert!(Rect { l: 0.0, t: 0.0, r: 60.0, b: 60.0 }.touches_quad(&diamond));
        // 안에 통째로 들어가도, 통째로 감싸도 고른다.
        assert!(Rect { l: 90.0, t: 90.0, r: 110.0, b: 110.0 }.touches_quad(&diamond));
        assert!(Rect { l: -10.0, t: -10.0, r: 210.0, b: 210.0 }.touches_quad(&diamond));
        // 반듯한 네모는 예전과 같다.
        let plain = [(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)];
        assert!(Rect { l: 40.0, t: 40.0, r: 80.0, b: 80.0 }.touches_quad(&plain));
        assert!(!Rect { l: 60.0, t: 60.0, r: 80.0, b: 80.0 }.touches_quad(&plain));
    }

    fn all(distance: f32) -> SnapOpts {
        SnapOpts { distance, screen: true, sources: true, center: true }
    }

    #[test]
    fn rect_wraps_points_and_reports_overlap() {
        let r = Rect::around(&[(10.0, 5.0), (-2.0, 30.0), (4.0, 4.0)]).unwrap();
        assert_eq!(r, Rect { l: -2.0, t: 4.0, r: 10.0, b: 30.0 });
        assert!(Rect::around(&[]).is_none());
        assert!(r.touches(&Rect { l: 9.0, t: 29.0, r: 50.0, b: 60.0 }));
        assert!(!r.touches(&Rect { l: 11.0, t: 0.0, r: 50.0, b: 60.0 }));
    }

    #[test]
    fn snaps_edges_to_the_screen() {
        let own = Rect { l: 6.0, t: 300.0, r: 406.0, b: 500.0 };
        let snap = snap_move(own, CANVAS, &[], &all(10.0));
        assert_eq!(snap.dx, -6.0);
        assert_eq!(snap.dy, 0.0);
        assert_eq!(snap.guides, vec![(true, 0.0)]);
    }

    #[test]
    fn snaps_the_middle_only_when_asked() {
        let own = Rect { l: 757.0, t: 100.0, r: 1157.0, b: 200.0 }; // 가운데 957
        let with = snap_move(own, CANVAS, &[], &all(10.0));
        assert_eq!(with.dx, 3.0);
        let without = snap_move(own, CANVAS, &[], &SnapOpts { center: false, ..all(10.0) });
        assert_eq!(without.dx, 0.0);
    }

    #[test]
    fn snaps_to_other_sources_and_picks_the_closest() {
        let own = Rect { l: 500.0, t: 400.0, r: 700.0, b: 600.0 };
        let others = [Rect { l: 100.0, t: 100.0, r: 495.0, b: 393.0 }, Rect { l: 708.0, t: 0.0, r: 900.0, b: 50.0 }];
        let snap = snap_move(own, CANVAS, &others, &all(10.0));
        // 왼쪽 가장자리는 495 까지 5, 오른쪽 가장자리는 708 까지 8 → 가까운 쪽으로.
        assert_eq!(snap.dx, -5.0);
        assert_eq!(snap.dy, -7.0);
        let none = snap_move(own, CANVAS, &others, &SnapOpts { sources: false, ..all(10.0) });
        assert_eq!((none.dx, none.dy), (0.0, 0.0));
    }

    #[test]
    fn does_nothing_when_switched_off() {
        let own = Rect { l: 2.0, t: 2.0, r: 50.0, b: 50.0 };
        assert_eq!(snap_move(own, CANVAS, &[], &SnapOpts::off()), Snap::default());
        assert_eq!(snap_move(own, CANVAS, &[], &all(0.0)), Snap::default());
    }

    #[test]
    fn snaps_a_dragged_handle_only_on_its_axes() {
        let snap = snap_point((1915.0, 1076.0), (true, false), CANVAS, &[], &all(10.0));
        assert_eq!((snap.dx, snap.dy), (5.0, 0.0));
        let both = snap_point((1915.0, 1076.0), (true, true), CANVAS, &[], &all(10.0));
        assert_eq!((both.dx, both.dy), (5.0, 4.0));
    }

    #[test]
    fn rotation_sticks_to_fifteen_degrees_with_shift() {
        assert_eq!(snap_rotation(22.0, 0.0, true, false), 15.0);
        assert_eq!(snap_rotation(23.0, 0.0, true, false), 30.0);
        assert_eq!(snap_rotation(356.0, 0.0, true, false), 0.0);
        assert_eq!(snap_rotation(-10.0, 0.0, true, false), 345.0);
    }

    #[test]
    fn rotation_sticks_near_45_degree_steps_unless_ctrl() {
        assert_eq!(snap_rotation(88.0, 10.0, false, false), 90.0);
        assert_eq!(snap_rotation(357.5, 10.0, false, false), 0.0);
        assert_eq!(snap_rotation(12.0, 10.0, false, false), 10.0);
        assert_eq!(snap_rotation(60.0, 10.0, false, false), 60.0);
        assert_eq!(snap_rotation(88.0, 10.0, false, true), 88.0);
    }

    #[test]
    fn pointer_straight_up_means_no_rotation() {
        assert!((pointer_angle((100.0, 100.0), (100.0, 20.0)) - 0.0).abs() < 1e-3);
        assert!((pointer_angle((100.0, 100.0), (180.0, 100.0)) - 90.0).abs() < 1e-3);
        assert!((pointer_angle((100.0, 100.0), (100.0, 180.0)) - 180.0).abs() < 1e-3);
        assert!((pointer_angle((100.0, 100.0), (20.0, 100.0)) - 270.0).abs() < 1e-3);
    }

    #[test]
    fn rotating_about_a_centre_keeps_the_distance() {
        let (x, y) = rotate_about((110.0, 100.0), (100.0, 100.0), 90.0);
        assert!((x - 100.0).abs() < 1e-3 && (y - 110.0).abs() < 1e-3);
        let (x, y) = rotate_about((110.0, 100.0), (100.0, 100.0), 360.0);
        assert!((x - 110.0).abs() < 1e-3 && (y - 100.0).abs() < 1e-3);
    }

    #[test]
    fn stretch_keeps_the_ratio_on_corners_only() {
        // 오른쪽 아래 모서리를 가로로 더 많이 끌었다.
        assert_eq!(stretch((200.0, 100.0), (400.0, 120.0), (1.0, 1.0), Some(2.0)), (400.0, 200.0));
        // 비율을 지키지 않으면 끈 그대로.
        assert_eq!(stretch((200.0, 100.0), (400.0, 120.0), (1.0, 1.0), None), (400.0, 120.0));
        // 옆 손잡이는 비율을 지키라고 해도 한 축만 바뀐다.
        assert_eq!(stretch((200.0, 100.0), (300.0, 999.0), (1.0, 0.0), Some(2.0)), (300.0, 100.0));
        // 왼쪽 위 손잡이는 방향이 반대다.
        assert_eq!(stretch((200.0, 100.0), (-300.0, -150.0), (-1.0, -1.0), None), (300.0, 150.0));
        // 고정점을 넘어가도 뒤집히지 않고 가장 작은 크기에서 멈춘다.
        assert_eq!(stretch((200.0, 100.0), (-50.0, 40.0), (1.0, 1.0), None), (8.0, 40.0));
    }

    #[test]
    fn fit_view_centres_the_canvas() {
        let view = view_of((960.0, 600.0), CANVAS, &ViewSpec::default());
        assert_eq!(view.scale, 0.5);
        assert_eq!((view.x, view.y), (0.0, 30.0));
    }

    #[test]
    fn fixed_view_uses_zoom_and_scroll() {
        let spec = ViewSpec { fixed: true, zoom: 1.0, sx: -100.0, sy: 20.0 };
        let view = view_of((960.0, 540.0), CANVAS, &spec);
        assert_eq!(view.scale, 1.0);
        assert_eq!((view.x, view.y), (-580.0, -250.0));
        // 말이 안 되는 배율은 창에 맞춤으로 돌아간다.
        let broken = ViewSpec { fixed: true, zoom: f32::NAN, sx: 0.0, sy: 0.0 };
        assert_eq!(view_of((960.0, 540.0), CANVAS, &broken).scale, 0.5);
    }

    #[test]
    fn scroll_thumb_shows_only_when_something_is_cut_off() {
        assert_eq!(scroll_thumb(1000.0, 800.0, 100.0), None);
        // 내용이 창의 두 배이고 가운데를 보고 있다.
        let (start, len) = scroll_thumb(1000.0, 2000.0, -500.0).unwrap();
        assert!((start - 250.0).abs() < 1e-3 && (len - 500.0).abs() < 1e-3);
        // 왼쪽 끝을 보고 있으면 막대가 맨 앞에 온다.
        let (start, _) = scroll_thumb(1000.0, 2000.0, 0.0).unwrap();
        assert!(start.abs() < 1e-3);
    }
}
