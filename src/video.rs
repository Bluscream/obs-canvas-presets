//! Video settings a preset carries: canvas (base) and output (scaled)
//! resolution and frame rate, plus their profile-config representation.
//! Pure data and parsing; `apply` writes them to OBS.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A frame rate as OBS stores it: `num / den` frames per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fps {
    pub num: u32,
    pub den: u32,
}

impl Fps {
    /// OBS's *Common FPS Values* (`Video` / `FPSCommon`), as fractions.
    const COMMON: [(&'static str, u32, u32); 10] = [
        ("10", 10, 1),
        ("20", 20, 1),
        ("24 NTSC", 24_000, 1001),
        ("25 PAL", 25, 1),
        ("29.97", 30_000, 1001),
        ("30", 30, 1),
        ("48", 48, 1),
        ("50 PAL", 50, 1),
        ("59.94", 60_000, 1001),
        ("60", 60, 1),
    ];

    /// Parses `60`, `29.97`, `23.976`, `30000/1001` or an OBS common value
    /// such as `24 NTSC`. NTSC rates (x.97, x.94, 23.976) become their exact
    /// `/1001` fractions; other decimals are kept to three places.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some((_, num, den)) = Self::COMMON.iter().find(|(name, ..)| *name == text) {
            return Self::new(*num, *den);
        }
        if let Some((num, den)) = text.split_once('/') {
            return Self::new(num.trim().parse().ok()?, den.trim().parse().ok()?);
        }
        let value: f64 = text.parse().ok()?;
        if !(value.is_finite() && value > 0.0 && value <= 1000.0) {
            return None;
        }
        // NTSC: n * 1000 / 1001 for a whole n.
        let ntsc = (value * 1.001).round();
        if (ntsc * 1000.0 / 1001.0 - value).abs() < 0.005 && (value.fract() != 0.0) {
            return Self::new(to_u32(ntsc * 1000.0)?, 1001);
        }
        let milli = to_u32((value * 1000.0).round())?;
        Self::new(milli, 1000)
    }

    /// A reduced fraction; `None` for a zero numerator or denominator.
    pub fn new(num: u32, den: u32) -> Option<Self> {
        if num == 0 || den == 0 {
            return None;
        }
        let divisor = gcd(num, den);
        Some(Self {
            num: num / divisor,
            den: den / divisor,
        })
    }

    /// Frames per second as a float, for display and comparisons.
    pub fn value(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }

    /// Reads the profile's `Video` section the way OBS does: `FPSType` 0
    /// (common value), 1 (integer) or 2 (fraction).
    pub fn from_profile(fps_type: u64, common: Option<&str>, int: u64, num: u64, den: u64) -> Self {
        let parsed = match fps_type {
            1 => u32::try_from(int).ok().and_then(|n| Self::new(n, 1)),
            2 => u32::try_from(num)
                .ok()
                .zip(u32::try_from(den).ok())
                .and_then(|(n, d)| Self::new(n, d)),
            _ => common.and_then(Self::parse),
        };
        // OBS falls back to 30 fps for anything it cannot read.
        parsed.unwrap_or(Self { num: 30, den: 1 })
    }
}

/// How a frame rate is written to the profile, matching what OBS's own
/// Settings dialog would store, so *Settings → Video* shows it naturally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileFps {
    /// `FPSType` 0 with this `FPSCommon` value.
    Common(&'static str),
    /// `FPSType` 1 with this `FPSInt`.
    Integer(u32),
    /// `FPSType` 2 with `FPSNum` / `FPSDen`.
    Fraction(u32, u32),
}

impl Fps {
    pub fn profile_form(self) -> ProfileFps {
        if let Some((name, ..)) = Self::COMMON
            .iter()
            .find(|(_, num, den)| Self::new(*num, *den) == Some(self))
        {
            ProfileFps::Common(name)
        } else if self.den == 1 {
            ProfileFps::Integer(self.num)
        } else {
            ProfileFps::Fraction(self.num, self.den)
        }
    }
}

impl fmt::Display for Fps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            // Two decimals show NTSC rates the way OBS does (29.97, 59.94).
            write!(f, "{:.2}", self.value())
        }
    }
}

fn to_u32(value: f64) -> Option<u32> {
    // Range-checked above or by `try_from`; the cast only drops the (zero) fraction.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let int = value as u64;
    u32::try_from(int).ok()
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// A pixel size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Resolution {
    /// OBS accepts sizes from 8 to 16384 pixels per side.
    const RANGE: std::ops::RangeInclusive<u32> = 8..=16_384;

    pub fn new(width: u32, height: u32) -> Option<Self> {
        (Self::RANGE.contains(&width) && Self::RANGE.contains(&height))
            .then_some(Self { width, height })
    }

    /// Parses `1920x1080` (also with `×` or spaces).
    pub fn parse(text: &str) -> Option<Self> {
        let (w, h) = text.trim().split_once(['x', 'X', '×'])?;
        Self::new(w.trim().parse().ok()?, h.trim().parse().ok()?)
    }
}

impl fmt::Display for Resolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

/// Everything `obs_reset_video` changes that a preset sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Video {
    /// Base (canvas) resolution: the coordinate space sources live in.
    pub canvas: Resolution,
    /// Output (scaled) resolution sent to encoders.
    pub output: Resolution,
    pub fps: Fps,
}

impl fmt::Display for Video {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} → {} @ {} fps", self.canvas, self.output, self.fps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frame_rates() {
        assert_eq!(Fps::parse("60"), Fps::new(60, 1));
        assert_eq!(Fps::parse("29.97"), Fps::new(30_000, 1001));
        assert_eq!(Fps::parse("59.94"), Fps::new(60_000, 1001));
        assert_eq!(Fps::parse("23.976"), Fps::new(24_000, 1001));
        assert_eq!(Fps::parse("24 NTSC"), Fps::new(24_000, 1001));
        assert_eq!(Fps::parse("30000/1001"), Fps::new(30_000, 1001));
        assert_eq!(Fps::parse("12.5"), Fps::new(25, 2));
        assert_eq!(Fps::parse("50 PAL"), Fps::new(50, 1));
        for bad in ["0", "-30", "abc", "1/0", "", "inf", "5000"] {
            assert_eq!(Fps::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn fractions_are_reduced_and_displayed_like_obs() {
        assert_eq!(Fps::new(120, 2), Fps::new(60, 1));
        assert_eq!(Fps::new(60, 1).unwrap().to_string(), "60");
        assert_eq!(Fps::new(30_000, 1001).unwrap().to_string(), "29.97");
    }

    #[test]
    fn reads_every_profile_fps_type() {
        assert_eq!(
            Fps::from_profile(0, Some("59.94"), 0, 0, 0),
            Fps::new(60_000, 1001).unwrap()
        );
        assert_eq!(
            Fps::from_profile(1, None, 144, 0, 0),
            Fps::new(144, 1).unwrap()
        );
        assert_eq!(
            Fps::from_profile(2, None, 0, 30_000, 1001),
            Fps::new(30_000, 1001).unwrap()
        );
        assert_eq!(
            Fps::from_profile(0, Some("garbage"), 0, 0, 0),
            Fps::new(30, 1).unwrap()
        );
    }

    #[test]
    fn writes_the_form_obs_settings_would() {
        assert_eq!(
            Fps::new(30, 1).unwrap().profile_form(),
            ProfileFps::Common("30")
        );
        assert_eq!(
            Fps::new(60_000, 1001).unwrap().profile_form(),
            ProfileFps::Common("59.94")
        );
        assert_eq!(
            Fps::new(144, 1).unwrap().profile_form(),
            ProfileFps::Integer(144)
        );
        assert_eq!(
            Fps::new(25, 2).unwrap().profile_form(),
            ProfileFps::Fraction(25, 2)
        );
        // Every common form reads back as the same rate.
        for (name, num, den) in Fps::COMMON {
            assert_eq!(
                Fps::from_profile(0, Some(name), 0, 0, 0),
                Fps::new(num, den).unwrap()
            );
        }
    }

    #[test]
    fn parses_resolutions() {
        assert_eq!(Resolution::parse("1920x1080"), Resolution::new(1920, 1080));
        assert_eq!(
            Resolution::parse(" 1080 × 1920 "),
            Resolution::new(1080, 1920)
        );
        assert_eq!(Resolution::parse("4x4"), None);
        assert_eq!(Resolution::parse("1920"), None);
    }
}
