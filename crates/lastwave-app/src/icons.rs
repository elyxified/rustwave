use std::sync::OnceLock;

use iced::widget::canvas::{self, Canvas, Fill, Frame, Path, path::Builder};
use iced::widget::{row, text};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Renderer, Theme, mouse};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Play,
    Pause,
    SkipPrev,
    SkipNext,
    Shuffle,
    Repeat,
    RepeatOne,
    VolumeHigh,
    VolumeLow,
    VolumeMute,
    HeartFilled,
    HeartOutline,
    Menu,
    Search,
    Back,
    Forward,
    ChevronDown,
    ChevronRight,
    Close,
    MoreDots,
    Expand,
    Refresh,
    Download,
    Folder,
    Settings,
    Sliders,
    QueueList,
    Lyrics,
    Sparkles,
    Palette,
    Plug,
    Cloud,
    Flask,
    Info,
    CheckOn,
    CheckOff,
    Disc,
    Dot,
    Home,
    Chart,
    Podcast,
    MusicNote,
}

const PATH_PLAY: &str = "M7 4.5v15l12-7.5z";
const PATH_PAUSE: &str = "M6.5 5h4v14h-4zm7 0h4v14h-4z";
const PATH_SKIP_PREV: &str = "M6 5h2.4v14H6zm3.6 7L19 5.5v13z";
const PATH_SKIP_NEXT: &str = "M15.6 5H18v14h-2.4zM5 5.5L14.4 12 5 18.5z";
const PATH_SHUFFLE: &str = "M10.6 9.2L5.4 4 4 5.4l5.2 5.2 1.4-1.4zM14.5 4l2 2L4 18.6 5.4 20 18 7.4l2 2V4h-5.5zm.3 9.4l-1.4 1.4 3.1 3.1L14.5 20H20v-5.5l-2 2-3.2-3.1z";
const PATH_REPEAT: &str = "M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z";
const PATH_REPEAT_ONE: &str = "M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4zm-4-2V9h-1l-2 1v1h1.5v4H13z";
const PATH_VOL_HIGH: &str = "M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.8-1-3.3-2.5-4v8c1.5-.7 2.5-2.2 2.5-4zM14 3.2v2.1c2.9.9 5 3.5 5 6.7s-2.1 5.8-5 6.7v2.1c4-.9 7-4.5 7-8.8s-3-7.9-7-8.8z";
const PATH_VOL_LOW: &str = "M5 9v6h4l5 5V4L9 9H5zm11.5 3c0-1.8-1-3.3-2.5-4v8c1.5-.7 2.5-2.2 2.5-4z";
const PATH_VOL_MUTE: &str = "M16.5 12c0-1.8-1-3.3-2.5-4v2.2l2.5 2.5zm2.5 0c0 .9-.2 1.8-.5 2.6l1.5 1.5c.7-1.2 1-2.6 1-4.1 0-4.3-3-7.9-7-8.8v2.1c2.9.9 5 3.5 5 6.7zM4.3 3L3 4.3 7.7 9H3v6h4l5 5v-6.7l4.3 4.3c-.7.5-1.4.9-2.3 1.2v2.1c1.4-.3 2.6-.9 3.7-1.8L19.7 21 21 19.7l-9-9L4.3 3zM12 4L9.9 6.1 12 8.2V4z";
const PATH_HEART_FILLED: &str = "M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z";
const PATH_HEART_OUTLINE: &str = "M16.5 3c-1.74 0-3.41.81-4.5 2.09C10.91 3.81 9.24 3 7.5 3 4.42 3 2 5.42 2 8.5c0 3.78 3.4 6.86 8.55 11.54L12 21.35l1.45-1.32C18.6 15.36 22 12.28 22 8.5 22 5.42 19.58 3 16.5 3zm-4.4 15.55l-.1.1-.1-.1C7.14 14.24 4 11.39 4 8.5 4 6.5 5.5 5 7.5 5c1.54 0 3.04.99 3.57 2.36h1.87C13.46 5.99 14.96 5 16.5 5c2 0 3.5 1.5 3.5 3.5 0 2.89-3.14 5.74-7.9 10.05z";
const PATH_MENU: &str = "M3 6h18v2H3zm0 5h18v2H3zm0 5h18v2H3z";
const PATH_SEARCH: &str = "M15.5 14h-.79l-.28-.27A6.5 6.5 0 1 0 14 15.5l.27.28v.79l5 5L20.5 19l-5-5zm-6 0A4.5 4.5 0 1 1 14 9.5 4.5 4.5 0 0 1 9.5 14z";
const PATH_BACK: &str = "M15.4 7.4L14 6l-6 6 6 6 1.4-1.4L10.8 12z";
const PATH_FORWARD: &str = "M10 6L8.6 7.4 13.2 12l-4.6 4.6L10 18l6-6z";
const PATH_CHEVRON_DOWN: &str = "M7.4 8.6L12 13.2l4.6-4.6L18 10l-6 6-6-6z";
const PATH_CHEVRON_RIGHT: &str = PATH_FORWARD;
const PATH_CLOSE: &str = "M19 6.4L17.6 5 12 10.6 6.4 5 5 6.4 10.6 12 5 17.6 6.4 19 12 13.4 17.6 19 19 17.6 13.4 12z";
const PATH_MORE_DOTS: &str = "M6 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4zm6 0a2 2 0 1 0 0 4 2 2 0 0 0 0-4zm6 0a2 2 0 1 0 0 4 2 2 0 0 0 0-4z";
const PATH_EXPAND: &str = "M7 14H5v5h5v-2H7v-3zm-2-4h2V7h3V5H5v5zm12 7h-3v2h5v-5h-2v3zM14 5v2h3v3h2V5h-5z";
const PATH_REFRESH: &str = "M17.65 6.35A7.96 7.96 0 0 0 12 4a8 8 0 1 0 7.75 10h-2.1A6 6 0 1 1 16.2 7.8L13 11h7V4l-2.35 2.35z";
const PATH_DOWNLOAD: &str = "M5 20h14v-2H5v2zM19 9h-4V3H9v6H5l7 7 7-7z";
const PATH_FOLDER: &str = "M10 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z";
const PATH_SETTINGS: &str = "M19.14 12.94c.04-.3.06-.61.06-.94s-.02-.64-.07-.94l2.03-1.58a.5.5 0 0 0 .12-.61l-1.92-3.32a.5.5 0 0 0-.59-.22l-2.39.96a7.1 7.1 0 0 0-1.62-.94l-.36-2.54a.49.49 0 0 0-.48-.41h-3.84a.49.49 0 0 0-.47.41l-.36 2.54a7.3 7.3 0 0 0-1.63.94l-2.39-.96a.48.48 0 0 0-.59.22L2.74 8.87a.47.47 0 0 0 .12.61l2.03 1.58c-.05.3-.09.63-.09.94s.04.64.09.94l-2.03 1.58a.5.5 0 0 0-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6A3.6 3.6 0 1 1 12 8.4a3.6 3.6 0 0 1 0 7.2z";
const PATH_SLIDERS: &str = "M3 17v2h6v-2H3zM3 5v2h10V5H3zm10 16v-2h8v-2h-8v-2h-2v6h2zM7 9v2H3v2h4v2h2V9H7zm14 4v-2H11v2h10zm-6-4h2V7h4V5h-4V3h-2v6z";
const PATH_QUEUE_LIST: &str = "M3 6h14v2H3V6zm0 4h14v2H3v-2zm0 4h10v2H3v-2zm16-2v6l4-3-4-3z";
const PATH_LYRICS: &str = "M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z";
const PATH_SPARKLES: &str = "M12 2l2.1 5.9L20 10l-5.9 2.1L12 18l-2.1-5.9L4 10l5.9-2.1L12 2zm7 12l1.1 2.9L23 18l-2.9 1.1L19 22l-1.1-2.9L15 18l2.9-1.1L19 14z";
const PATH_PALETTE: &str = "M12 3a9 9 0 0 0 0 18c.83 0 1.5-.67 1.5-1.5 0-.39-.15-.74-.39-1.01-.23-.26-.38-.61-.38-.99 0-.83.67-1.5 1.5-1.5H16a5 5 0 0 0 5-5c0-4.42-4.03-8-9-8zm-5.5 9a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm3-4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm5 0a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm3 4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3z";
const PATH_PLUG: &str = "M16 7V3h-2v4h-4V3H8v4H6v5.5L9.5 16v5h5v-5L18 12.5V7h-2z";
const PATH_CLOUD: &str = "M19.35 10.04A7.49 7.49 0 0 0 12 4C9.11 4 6.6 5.64 5.35 8.04A5.99 5.99 0 0 0 0 14a6 6 0 0 0 6 6h13a5 5 0 0 0 .35-9.96z";
const PATH_FLASK: &str = "M7 2v2h1v4.5l-4.6 8.05A2 2 0 0 0 5.13 20h13.74a2 2 0 0 0 1.73-3.45L16 8.5V4h1V2H7zm3 2h4v5l2.5 4.4H7.5L10 9V4z";
const PATH_INFO: &str = "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm1 15h-2v-6h2v6zm0-8h-2V7h2v2z";
const PATH_CHECK_ON: &str = "M19 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2zm-9 14l-5-5 1.4-1.4L10 14.2l7.6-7.6L19 8l-9 9z";
const PATH_CHECK_OFF: &str = "M19 5v14H5V5h14m0-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2z";
const PATH_DISC: &str = "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 13a3 3 0 1 1 0-6 3 3 0 0 1 0 6zm0-4.2a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4z";
const PATH_HOME: &str = "M10 20v-6h4v6h5v-8h3L12 3 2 12h3v8z";
const PATH_CHART: &str = "M5 9.2h3V19H5zM10.6 5h2.8v14h-2.8zm5.6 8H19v6h-2.8z";
const PATH_PODCAST: &str = "M12 1a11 11 0 0 0-7.78 18.78l1.42-1.42A9 9 0 1 1 18.36 18.36l1.42 1.42A11 11 0 0 0 12 1zm0 5a6 6 0 0 0-4.24 10.24l1.42-1.42a4 4 0 1 1 5.64 0l1.42 1.42A6 6 0 0 0 12 6zm0 4a2 2 0 1 0 1.4 3.42L12 22h-2l.6-8.58A2 2 0 0 0 12 10z";
const PATH_MUSIC_NOTE: &str = "M12 3v10.55a4 4 0 1 0 2 3.45V7h5V3h-7z";

struct SvgPathParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SvgPathParser<'a> {
    fn new(d: &'a str) -> Self {
        Self {
            bytes: d.as_bytes(),
            pos: 0,
        }
    }

    fn skip_sep(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() || b == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn next_cmd(&mut self) -> Option<u8> {
        self.skip_sep();
        if self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic() {
            let c = self.bytes[self.pos];
            self.pos += 1;
            Some(c)
        } else {
            None
        }
    }

    fn has_num(&mut self) -> bool {
        self.skip_sep();
        self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b'0'..=b'9' | b'+' | b'-' | b'.')
    }

    fn next_num(&mut self) -> Option<f32> {
        self.skip_sep();
        if self.pos >= self.bytes.len() {
            return None;
        }
        let start = self.pos;
        if matches!(self.bytes[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let mut seen_dot = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() {
                self.pos += 1;
            } else if b == b'.' && !seen_dot {
                seen_dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()
            .and_then(|s| s.parse::<f32>().ok())
    }

    fn next_flag(&mut self) -> Option<bool> {
        self.skip_sep();
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'0' | b'1') {
            let f = self.bytes[self.pos] == b'1';
            self.pos += 1;
            Some(f)
        } else {
            None
        }
    }
}

/// Converts an SVG elliptical arc `(x0,y0) -> (x1,y1)` into cubic Bezier segments in `Builder`.
fn push_svg_arc(
    b: &mut Builder,
    x0: f32,
    y0: f32,
    rx_in: f32,
    ry_in: f32,
    x_rot_deg: f32,
    large_arc: bool,
    sweep: bool,
    x1: f32,
    y1: f32,
) {
    if (x0 - x1).abs() < 1e-5 && (y0 - y1).abs() < 1e-5 {
        return;
    }
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if rx < 1e-5 || ry < 1e-5 {
        b.line_to(Point::new(x1, y1));
        return;
    }

    let phi = (x_rot_deg as f64).to_radians();
    let (sin_p, cos_p) = phi.sin_cos();
    let dx2 = ((x0 - x1) as f64) * 0.5;
    let dy2 = ((y0 - y1) as f64) * 0.5;
    let x1p = cos_p * dx2 + sin_p * dy2;
    let y1p = -sin_p * dx2 + cos_p * dy2;

    let mut rx64 = rx as f64;
    let mut ry64 = ry as f64;
    let lambda = (x1p * x1p) / (rx64 * rx64) + (y1p * y1p) / (ry64 * ry64);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx64 *= s;
        ry64 *= s;
        rx = rx64 as f32;
        ry = ry64 as f32;
    }

    let rx2 = rx64 * rx64;
    let ry2 = ry64 * ry64;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = (rx2 * y1p2 + ry2 * x1p2).max(1e-12);
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let factor = sign * (num / den).sqrt();
    let cxp = factor * ((rx64 * y1p) / ry64);
    let cyp = factor * (-(ry64 * x1p) / rx64);

    let cx = cos_p * cxp - sin_p * cyp + ((x0 + x1) as f64) * 0.5;
    let cy = sin_p * cxp + cos_p * cyp + ((y0 + y1) as f64) * 0.5;

    let vec_angle = |ux: f64, uy: f64, vx: f64, vy: f64| -> f64 {
        let dot = ux * vx + uy * vy;
        let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt().max(1e-12);
        let a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 { -a } else { a }
    };

    let ux = (x1p - cxp) / rx64;
    let uy = (y1p - cyp) / ry64;
    let vx = (-x1p - cxp) / rx64;
    let vy = (-y1p - cyp) / ry64;

    let theta1 = vec_angle(1.0, 0.0, ux, uy);
    let mut dtheta = vec_angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f64::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f64::consts::TAU;
    }

    let segs = ((dtheta.abs() / std::f64::consts::FRAC_PI_2).ceil() as usize).max(1);
    let delta = dtheta / (segs as f64);
    let alpha = (4.0 / 3.0) * (delta * 0.25).tan();

    for i in 0..segs {
        let t0 = theta1 + (i as f64) * delta;
        let t1 = t0 + delta;
        let (s0, c0) = t0.sin_cos();
        let (s1, c1) = t1.sin_cos();

        let p1x = c0 - alpha * s0;
        let p1y = s0 + alpha * c0;
        let p2x = c1 + alpha * s1;
        let p2y = s1 - alpha * c1;

        let map = |px: f64, py: f64| -> Point {
            let ex = px * (rx as f64);
            let ey = py * (ry as f64);
            Point::new(
                (cos_p * ex - sin_p * ey + cx) as f32,
                (sin_p * ex + cos_p * ey + cy) as f32,
            )
        };
        let end = if i + 1 == segs {
            Point::new(x1, y1)
        } else {
            map(c1, s1)
        };
        b.bezier_curve_to(map(p1x, p1y), map(p2x, p2y), end);
    }
}

fn compile_svg_path(d: &str) -> Path {
    let mut b = Builder::new();
    let mut p = SvgPathParser::new(d);
    let mut cmd = 0u8;
    let mut cx = 0.0_f32;
    let mut cy = 0.0_f32;
    let mut sx = 0.0_f32;
    let mut sy = 0.0_f32;
    let mut last_ctrl: Option<(f32, f32)> = None;

    loop {
        if let Some(next_c) = p.next_cmd() {
            cmd = next_c;
        } else if !p.has_num() {
            break;
        }
        match cmd {
            b'M' | b'm' => {
                let Some(x) = p.next_num() else { break };
                let Some(y) = p.next_num() else { break };
                let rel = cmd == b'm';
                cx = if rel { cx + x } else { x };
                cy = if rel { cy + y } else { y };
                sx = cx;
                sy = cy;
                b.move_to(Point::new(cx, cy));
                last_ctrl = None;
                // Implicit subsequent coordinate pairs after M/m are LineTo commands.
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' | b'l' => {
                let Some(x) = p.next_num() else { break };
                let Some(y) = p.next_num() else { break };
                if cmd == b'l' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                b.line_to(Point::new(cx, cy));
                last_ctrl = None;
            }
            b'H' | b'h' => {
                let Some(x) = p.next_num() else { break };
                cx = if cmd == b'h' { cx + x } else { x };
                b.line_to(Point::new(cx, cy));
                last_ctrl = None;
            }
            b'V' | b'v' => {
                let Some(y) = p.next_num() else { break };
                cy = if cmd == b'v' { cy + y } else { y };
                b.line_to(Point::new(cx, cy));
                last_ctrl = None;
            }
            b'C' | b'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    p.next_num(),
                    p.next_num(),
                    p.next_num(),
                    p.next_num(),
                    p.next_num(),
                    p.next_num(),
                ) else {
                    break;
                };
                let (ax1, ay1, ax2, ay2, ax, ay) = if cmd == b'c' {
                    (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x1, y1, x2, y2, x, y)
                };
                b.bezier_curve_to(Point::new(ax1, ay1), Point::new(ax2, ay2), Point::new(ax, ay));
                last_ctrl = Some((ax2, ay2));
                cx = ax;
                cy = ay;
            }
            b'S' | b's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) =
                    (p.next_num(), p.next_num(), p.next_num(), p.next_num())
                else {
                    break;
                };
                let (ax1, ay1) = match last_ctrl {
                    Some((lx, ly)) => (2.0 * cx - lx, 2.0 * cy - ly),
                    None => (cx, cy),
                };
                let (ax2, ay2, ax, ay) = if cmd == b's' {
                    (cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x2, y2, x, y)
                };
                b.bezier_curve_to(Point::new(ax1, ay1), Point::new(ax2, ay2), Point::new(ax, ay));
                last_ctrl = Some((ax2, ay2));
                cx = ax;
                cy = ay;
            }
            b'Q' | b'q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) =
                    (p.next_num(), p.next_num(), p.next_num(), p.next_num())
                else {
                    break;
                };
                let (ax1, ay1, ax, ay) = if cmd == b'q' {
                    (cx + x1, cy + y1, cx + x, cy + y)
                } else {
                    (x1, y1, x, y)
                };
                b.quadratic_curve_to(Point::new(ax1, ay1), Point::new(ax, ay));
                last_ctrl = None;
                cx = ax;
                cy = ay;
            }
            b'A' | b'a' => {
                let (Some(rx), Some(ry), Some(rot), Some(la), Some(sw), Some(x), Some(y)) = (
                    p.next_num(),
                    p.next_num(),
                    p.next_num(),
                    p.next_flag(),
                    p.next_flag(),
                    p.next_num(),
                    p.next_num(),
                ) else {
                    break;
                };
                let (ax, ay) = if cmd == b'a' {
                    (cx + x, cy + y)
                } else {
                    (x, y)
                };
                push_svg_arc(&mut b, cx, cy, rx, ry, rot, la, sw, ax, ay);
                last_ctrl = None;
                cx = ax;
                cy = ay;
            }
            b'Z' | b'z' => {
                b.close();
                cx = sx;
                cy = sy;
                last_ctrl = None;
                cmd = 0;
            }
            _ => break,
        }
    }
    b.build()
}

fn cached_path(kind: IconKind) -> &'static Path {
    macro_rules! slot {
        ($d:expr) => {{
            static CACHE: OnceLock<Path> = OnceLock::new();
            CACHE.get_or_init(|| compile_svg_path($d))
        }};
    }
    match kind {
        IconKind::Play => slot!(PATH_PLAY),
        IconKind::Pause => slot!(PATH_PAUSE),
        IconKind::SkipPrev => slot!(PATH_SKIP_PREV),
        IconKind::SkipNext => slot!(PATH_SKIP_NEXT),
        IconKind::Shuffle => slot!(PATH_SHUFFLE),
        IconKind::Repeat => slot!(PATH_REPEAT),
        IconKind::RepeatOne => slot!(PATH_REPEAT_ONE),
        IconKind::VolumeHigh => slot!(PATH_VOL_HIGH),
        IconKind::VolumeLow => slot!(PATH_VOL_LOW),
        IconKind::VolumeMute => slot!(PATH_VOL_MUTE),
        IconKind::HeartFilled => slot!(PATH_HEART_FILLED),
        IconKind::HeartOutline => slot!(PATH_HEART_OUTLINE),
        IconKind::Menu => slot!(PATH_MENU),
        IconKind::Search => slot!(PATH_SEARCH),
        IconKind::Back => slot!(PATH_BACK),
        IconKind::Forward => slot!(PATH_FORWARD),
        IconKind::ChevronDown => slot!(PATH_CHEVRON_DOWN),
        IconKind::ChevronRight => slot!(PATH_CHEVRON_RIGHT),
        IconKind::Close => slot!(PATH_CLOSE),
        IconKind::MoreDots => slot!(PATH_MORE_DOTS),
        IconKind::Expand => slot!(PATH_EXPAND),
        IconKind::Refresh => slot!(PATH_REFRESH),
        IconKind::Download => slot!(PATH_DOWNLOAD),
        IconKind::Folder => slot!(PATH_FOLDER),
        IconKind::Settings => slot!(PATH_SETTINGS),
        IconKind::Sliders => slot!(PATH_SLIDERS),
        IconKind::QueueList => slot!(PATH_QUEUE_LIST),
        IconKind::Lyrics => slot!(PATH_LYRICS),
        IconKind::Sparkles => slot!(PATH_SPARKLES),
        IconKind::Palette => slot!(PATH_PALETTE),
        IconKind::Plug => slot!(PATH_PLUG),
        IconKind::Cloud => slot!(PATH_CLOUD),
        IconKind::Flask => slot!(PATH_FLASK),
        IconKind::Info => slot!(PATH_INFO),
        IconKind::CheckOn => slot!(PATH_CHECK_ON),
        IconKind::CheckOff => slot!(PATH_CHECK_OFF),
        IconKind::Disc => slot!(PATH_DISC),
        IconKind::Dot => {
            static DOT: OnceLock<Path> = OnceLock::new();
            DOT.get_or_init(|| Path::circle(Point::new(12.0, 12.0), 5.0))
        }
        IconKind::Home => slot!(PATH_HOME),
        IconKind::Chart => slot!(PATH_CHART),
        IconKind::Podcast => slot!(PATH_PODCAST),
        IconKind::MusicNote => slot!(PATH_MUSIC_NOTE),
    }
}

struct VectorIconProgram {
    path: &'static Path,
    color: Color,
}

impl<M> canvas::Program<M> for VectorIconProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let scale = bounds.width.min(bounds.height) / 24.0;
        if scale > 0.0 {
            frame.translate(iced::Vector::new(
                (bounds.width - 24.0 * scale) * 0.5,
                (bounds.height - 24.0 * scale) * 0.5,
            ));
            frame.scale(scale);
            frame.fill(
                self.path,
                Fill {
                    style: canvas::Style::Solid(self.color),
                    rule: canvas::fill::Rule::NonZero,
                },
            );
        }
        vec![frame.into_geometry()]
    }
}

pub fn ui_icon<'a, M: 'a>(kind: IconKind, size: f32, color: Color) -> Element<'a, M> {
    Canvas::new(VectorIconProgram {
        path: cached_path(kind),
        color,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .into()
}

pub fn icon_label<'a, M: 'a>(
    kind: IconKind,
    label: impl Into<String>,
    icon_size: f32,
    text_size: f32,
    color: Color,
) -> Element<'a, M> {
    let s = label.into();
    let adv = !s.is_ascii();
    let mut txt = text(s).size(text_size).color(color);
    if adv {
        txt = txt.shaping(iced::widget::text::Shaping::Advanced);
    }
    row![ui_icon(kind, icon_size, color), txt]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_all_vector_icons_without_panicking() {
        let all = [
            IconKind::Play,
            IconKind::Pause,
            IconKind::SkipPrev,
            IconKind::SkipNext,
            IconKind::Shuffle,
            IconKind::Repeat,
            IconKind::RepeatOne,
            IconKind::VolumeHigh,
            IconKind::VolumeLow,
            IconKind::VolumeMute,
            IconKind::HeartFilled,
            IconKind::HeartOutline,
            IconKind::Menu,
            IconKind::Search,
            IconKind::Back,
            IconKind::Forward,
            IconKind::ChevronDown,
            IconKind::ChevronRight,
            IconKind::Close,
            IconKind::MoreDots,
            IconKind::Expand,
            IconKind::Refresh,
            IconKind::Download,
            IconKind::Folder,
            IconKind::Settings,
            IconKind::Sliders,
            IconKind::QueueList,
            IconKind::Lyrics,
            IconKind::Sparkles,
            IconKind::Palette,
            IconKind::Plug,
            IconKind::Cloud,
            IconKind::Flask,
            IconKind::Info,
            IconKind::CheckOn,
            IconKind::CheckOff,
            IconKind::Disc,
            IconKind::Dot,
            IconKind::Home,
            IconKind::Chart,
            IconKind::Podcast,
            IconKind::MusicNote,
        ];
        for kind in all {
            let p = cached_path(kind);
            let _ = format!("{:?}", p);
        }
    }
}
