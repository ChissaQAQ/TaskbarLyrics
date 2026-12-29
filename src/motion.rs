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
/// 自动避让按任务栏物理像素定位。source 是左侧被新图标占用、需要裁去的宽度。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: i32,
    pub source: i32,
    pub width: i32,
    pub alpha: u8,
}
#[derive(Default)]
pub struct Glide {
    start: u64,
    duration: u64,
    offset: i32,
    opacity: u8,
}
impl Glide {
    pub fn moving(&self) -> bool {
        self.duration != 0
    }
    pub fn begin(&mut self, now: u64, from: i32, to: i32, width: i32, scale: f32, alpha: u8) {
        let delta = from - to;
        let distance = delta.abs() as f32 / scale;
        // 不能穿过图标排。跨区时只在新空档内做短距离的进入动画。
        let jump = delta.abs() > width / 2 || distance > 160.;
        self.start = now;
        self.offset = if jump {
            delta.signum() * (14. * scale).round() as i32
        } else {
            delta
        };
        self.opacity = if jump { 0 } else { alpha };
        self.duration = if distance < 2. && alpha == 255 {
            0
        } else if jump {
            220
        } else {
            (170. + distance * 0.65).min(260.) as u64
        };
    }
    pub fn frame(&mut self, now: u64, target: i32, width: i32, gap: (i32, i32)) -> Placement {
        let elapsed = now.saturating_sub(self.start);
        if elapsed >= self.duration {
            self.duration = 0;
            return Placement {
                x: target,
                source: 0,
                width,
                alpha: 255,
            };
        }
        let t = elapsed as f32 / self.duration as f32;
        // 目标跟随当前内容宽度，悬停展开和右对齐无需重新启停位移动画。
        let offset = (self.offset as f32 * (1. - sine(t))).round() as i32;
        let left = target + offset.clamp(-width / 2, width / 2);
        let x = left.max(gap.0);
        Placement {
            x,
            source: x - left,
            width: (left + width).min(gap.1) - x,
            alpha: mix(self.opacity as f32, 255., window(t, 0., 0.85)).round() as u8,
        }
    }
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
// 动画被反向操作打断时，用上一帧实际的值作为起点。首次绘制直接就位。
#[derive(Default)]
pub struct Tween {
    target: Option<f32>,
    from: f32,
    start: u64,
    duration: u64,
    pub value: f32,
}
impl Tween {
    pub fn update(&mut self, now: u64, target: f32, duration: u64, delay: u64) -> f32 {
        if duration == 0 || self.target.is_none() {
            self.value = target;
        }
        if self.target != Some(target) {
            self.target = Some(target);
            self.from = self.value;
            self.start = now + delay;
            self.duration = duration;
        }
        let elapsed = now.saturating_sub(self.start);
        self.value = if elapsed >= self.duration || self.value == target {
            target
        } else {
            mix(
                self.from,
                target,
                sine(elapsed as f32 / self.duration as f32),
            )
        };
        self.value
    }
    fn moving(&self) -> bool {
        self.target.is_some_and(|v| v != self.value)
    }
}

// 只用于绘制，不保留在播放器或图片缓存内。正常换图交给 CPUI 混合；
// 只有连续切歌打断淡变时才需要合成一张中间图。
#[derive(Default)]
pub struct Artwork {
    initialized: bool,
    start: u64,
    pub previous: Option<Vec<u8>>,
    pub current: Option<Vec<u8>>,
    pub previous_alpha: f32,
    pub progress: f32,
}
impl Artwork {
    pub fn opacity(&self) -> f32 {
        let old = if self.previous.is_some() {
            self.previous_alpha
        } else {
            0.
        };
        mix(old, self.current.is_some() as u8 as f32, self.progress)
    }
    pub fn update(&mut self, now: u64, pixels: Option<&[u8]>, animate: bool) {
        if !self.initialized || !animate {
            if self.current.as_deref() != pixels {
                self.current = pixels.map(<[u8]>::to_vec);
            }
            self.previous = None;
            self.progress = 1.;
            self.initialized = true;
            return;
        }
        if self.current.as_deref() != pixels {
            let opacity = self.opacity();
            if let Some(mut displayed) = self.current.take() {
                if let Some(old) = &self.previous
                    && self.progress < 1.
                    && opacity > 0.
                {
                    let amount = self.progress / opacity;
                    for (dst, &src) in displayed.iter_mut().zip(old) {
                        *dst = mix(src as f32, *dst as f32, amount).round() as u8;
                    }
                }
                self.previous = Some(displayed);
            }
            self.previous_alpha = opacity;
            self.current = pixels.map(<[u8]>::to_vec);
            self.start = now;
            self.progress = 0.;
        }
        if self.progress < 1. {
            let duration = if self.current.is_some() { 220. } else { 140. };
            self.progress = window(now.saturating_sub(self.start) as f32 / duration, 0., 1.);
            if self.progress >= 1. {
                self.previous = None;
            }
        }
    }
}
#[derive(Default, Clone, Copy)]
pub struct Layers {
    pub mask: f32,
    pub slide: f32,
    pub info: f32,
    pub lyrics: f32,
}
#[derive(Default)]
pub struct Display {
    pub current: Layers,
    from: Layers,
    mode: Option<(bool, bool, bool)>,
    start: u64,
    pub moving: bool,
}
impl Display {
    pub fn update(&mut self, now: u64, hover: bool, info: bool, buttons: bool) -> Layers {
        let goal = Layers {
            mask: hover as u8 as f32,
            slide: buttons as u8 as f32,
            info: info as u8 as f32,
            lyrics: (!info) as u8 as f32,
        };
        let mode = Some((hover, info, buttons));
        if self.mode.is_none() {
            self.current = goal;
        } else if self.mode != mode {
            // 动画反向时从最后实际显示的帧接手，避免跳回端点。
            self.from = self.current;
            self.start = now;
            self.moving = true;
        }
        self.mode = mode;
        let t = (now - self.start) as f32 / HOVER;
        if !self.moving || t >= 1. {
            self.moving = false;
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
    pub width: Tween,
    pub mask_width: Tween,
    pub pause: Tween,
    pub artwork: Artwork,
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
        self.pending
            || self.old.is_some()
            || self.display.moving
            || self.scrolling
            || self.width.moving()
            || self.mask_width.moving()
            || self.pause.moving()
            || self.artwork.initialized && self.artwork.progress < 1.
    }
}
