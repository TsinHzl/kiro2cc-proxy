//! 客户端输入及缓存 Token 展示比例。用万分比保存，逐项向上取整。
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, Ordering};

const UNIT: u32 = 10_000;
static CURRENT: AtomicU32 = AtomicU32::new(UNIT);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct ClientTokenScale(u32);

impl ClientTokenScale {
    pub const ONE: Self = Self(UNIT);

    pub fn current() -> Self {
        Self(CURRENT.load(Ordering::Relaxed))
    }

    pub fn activate(self) {
        CURRENT.store(self.0, Ordering::Relaxed);
    }

    pub fn apply(self, tokens: i32) -> i32 {
        let scaled = u64::from(tokens.max(0) as u32) * u64::from(self.0);
        scaled.div_ceil(u64::from(UNIT)).min(i32::MAX as u64) as i32
    }
}

impl From<bool> for ClientTokenScale {
    fn from(enabled: bool) -> Self {
        if enabled { Self::ONE } else { Self(6657) }
    }
}

impl From<ClientTokenScale> for f64 {
    fn from(scale: ClientTokenScale) -> Self {
        f64::from(scale.0) / f64::from(UNIT)
    }
}

impl TryFrom<f64> for ClientTokenScale {
    type Error = &'static str;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        let units = (value * f64::from(UNIT)).round();
        if !(0.0001..=10.0).contains(&value) || units / f64::from(UNIT) != value {
            return Err("Token 上报比例须为 0.0001–10，最多四位小数");
        }
        Ok(Self(units as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_bounds_precision_and_rounding() {
        for value in [0.0, -1.0, 10.0001, 0.12345, f64::NAN, f64::INFINITY] {
            assert!(ClientTokenScale::try_from(value).is_err());
        }
        for (ratio, input, expected) in [
            (0.0001, 1, 1),
            (0.8, 11, 9),
            (1.0, 100, 100),
            (1.1, 100, 110),
            (1.2, 100_000, 120_000),
            (10.0, i32::MAX, i32::MAX),
            (10.0, -1, 0),
        ] {
            let scale = ClientTokenScale::try_from(ratio).unwrap();
            assert_eq!(scale.apply(input), expected);
            assert_eq!(f64::from(scale), ratio);
        }
    }
}
