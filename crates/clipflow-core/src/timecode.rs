//! Frame rates and time conversion for editor interchange formats.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct FrameRate {
    pub num: u32,
    pub den: u32,
}

impl FrameRate {
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }

    pub fn fps(&self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// Normalize odd rationals (e.g. 2997/100) to the standard NTSC forms.
    pub fn normalized(self) -> Self {
        let f = self.fps();
        for (n, d) in [(24000, 1001), (30000, 1001), (60000, 1001)] {
            if (f - n as f64 / d as f64).abs() < 0.01 {
                return Self::new(n, d);
            }
        }
        let r = f.round();
        if (f - r).abs() < 0.01 && r >= 1.0 {
            Self::new(r as u32, 1)
        } else {
            self
        }
    }

    /// NTSC (x/1001) rates.
    pub fn is_ntsc(&self) -> bool {
        self.den == 1001
    }

    /// Integer timebase as used by FCP7 XML (`<timebase>30</timebase>` + `<ntsc>`).
    pub fn timebase(&self) -> u32 {
        self.fps().round() as u32
    }

    /// Seconds → whole frames (rounded to nearest).
    pub fn frames(&self, seconds: f64) -> i64 {
        (seconds * self.fps()).round() as i64
    }

    /// FCPXML rational time string for a frame count, e.g. "1001/30000s".
    pub fn fcpx_time(&self, frames: i64) -> String {
        if frames == 0 {
            return "0s".into();
        }
        let n = frames * self.den as i64;
        let d = self.num as i64;
        let g = gcd(n.unsigned_abs(), d as u64) as i64;
        if d / g == 1 {
            format!("{}s", n / g)
        } else {
            format!("{}/{}s", n / g, d / g)
        }
    }

    /// Frame duration as FCPXML rational ("1001/30000s").
    pub fn fcpx_frame_duration(&self) -> String {
        format!("{}/{}s", self.den, self.num)
    }
}

impl Default for FrameRate {
    fn default() -> Self {
        Self::new(25, 1)
    }
}

/// "HH:MM:SS,mmm" as used by SRT.
pub fn srt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ntsc_and_fcpx_times() {
        let r = FrameRate::new(2997, 100).normalized();
        assert_eq!(r, FrameRate::new(30000, 1001));
        assert!(r.is_ntsc());
        assert_eq!(r.timebase(), 30);
        assert_eq!(r.fcpx_time(30), "30030/30000s".replace("30030/30000", "1001/1000"));
        let p = FrameRate::new(25, 1);
        assert_eq!(p.fcpx_time(50), "2s");
        assert_eq!(p.fcpx_time(1), "1/25s");
        assert_eq!(p.frames(1.02), 26);
    }
}
