// 与原版 OverlayWindow、KaraokeText 使用相同的时长和缓动。时间由宿主以毫秒传入。
pub const LINE: f32 = 360.;
const HOVER: f32 = 240.;
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
pub fn sine(t: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}
pub fn window(t: f32, a: f32, b: f32) -> f32 {
    let x = ((t - a) / (b - a)).clamp(0., 1.);
    x * x * (3. - 2. * x)
}
fn drawer(t: f32) -> f32 {
    if t <= 0. || t >= 1. {
        return t;
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..15 {
        let u = (lo + hi) * 0.5;
        let x = u * (1.2 + u * (-1.8 + 1.6 * u));
        if x < t { lo = u } else { hi = u }
    }
    window((lo + hi) * 0.5, 0., 1.)
}
pub fn marquee(age: f32, overflow: f32) -> f32 {
    let period = (overflow / 28.).clamp(2., 10.) * 1000.;
    overflow * sine((age / period) % 2.)
}
#[derive(Default, Clone, Copy)]
pub struct Layers {
    pub mask: f32,
    pub slide: f32,
    pub info: f32,
    pub lyrics: f32,
    pub width: f32,
}
#[derive(Default)]
pub struct Display {
    pub current: Layers,
    from: Layers,
    mode: Option<(bool, bool, bool)>,
    start: u64,
    pub moving: bool,
    pub hold: f32,
}
impl Display {
    pub fn update(
        &mut self,
        now: u64,
        hover: bool,
        info: bool,
        buttons: bool,
        width: f32,
    ) -> Layers {
        let goal = Layers {
            mask: hover as u8 as f32,
            slide: buttons as u8 as f32,
            info: info as u8 as f32,
            lyrics: (!info) as u8 as f32,
            width,
        };
        let mode = Some((hover, info, buttons));
        if self.mode.is_none() {
            self.current = goal;
        } else if self.mode != mode {
            // 动画反向时从最后实际显示的帧接手，避免跳回端点。
            self.from = self.current;
            self.hold = self.hold.max(self.from.width).max(width);
            self.start = now;
            self.moving = true;
        }
        self.mode = mode;
        let t = (now - self.start) as f32 / HOVER;
        if !self.moving || t >= 1. {
            self.moving = false;
            self.hold = 0.;
            self.current = goal;
        } else {
            let q = drawer(t);
            let fade = |a, b| {
                mix(
                    a,
                    b,
                    if b < a {
                        window(t, 0., 0.32)
                    } else {
                        window(t, 0.28, 0.9)
                    },
                )
            };
            self.current = Layers {
                mask: mix(self.from.mask, goal.mask, q),
                slide: mix(self.from.slide, goal.slide, q),
                info: fade(self.from.info, goal.info),
                lyrics: fade(self.from.lyrics, goal.lyrics),
                width: mix(self.from.width, goal.width, q),
            }
        }
        self.current
    }
}
#[derive(Default, Clone, Copy)]
pub struct Pose {
    pub width: f32,
    pub x: f32,
    pub y: f32,
    pub sx: f32,
    pub sy: f32,
    pub base: f32,
    pub opacity: f32,
    pub secondary: f32,
    pub sung: f32,
    pub timed: bool,
    pub size: f32,
}
pub struct Old {
    pub text: String,
    pub sub: String,
    pub pose: Pose,
}
#[derive(Default)]
pub struct Motion {
    pub now: u64,
    pub start: u64,
    pub last: Option<u64>,
    pub pose: Pose,
    pub old: Option<Old>,
    pub pending: bool,
    pub display: Display,
    pub pan: f32,
    pub sub_pan: f32,
    pub scrolling: bool,
}
impl Motion {
    pub fn change(&mut self, text: &mut String, sub: &mut String, next: &str) {
        if text != next && !self.pending {
            self.old = if self.pose.width > 0. && !text.is_empty() && !next.is_empty() {
                Some(Old {
                    text: std::mem::take(text),
                    sub: std::mem::take(sub),
                    pose: self.pose,
                })
            } else {
                None
            };
            self.pending = true;
        }
    }
    pub fn tick(&mut self) -> (f32, f32, f32) {
        let dt = self
            .last
            .replace(self.now)
            .map_or(0, |then| self.now.saturating_sub(then));
        let follow = if self.pending {
            self.start = self.now;
            self.pending = false;
            1.
        } else {
            1. - (-(dt as f32) / 150.).exp()
        };
        let age = (self.now - self.start) as f32;
        if age >= LINE {
            self.old = None
        }
        let t = if self.old.is_some() { age / LINE } else { 1. };
        (t, age, follow)
    }
    pub fn moving(&self) -> bool {
        self.pending || self.old.is_some() || self.display.moving || self.scrolling
    }
}
