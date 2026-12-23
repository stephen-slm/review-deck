//! PR size buckets: a port of `frontend/src/lib/prSizes.ts`.

use serde::{Deserialize, Serialize};

/// A PR size bucket, from `additions + deletions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PrSizeLabel {
    Xs,
    S,
    M,
    L,
    Xl,
    Xxl,
}

impl PrSizeLabel {
    /// Every bucket, smallest first (`PR_SIZE_ORDER`).
    pub const ORDER: [PrSizeLabel; 6] = [
        PrSizeLabel::Xs,
        PrSizeLabel::S,
        PrSizeLabel::M,
        PrSizeLabel::L,
        PrSizeLabel::Xl,
        PrSizeLabel::Xxl,
    ];

    /// The badge text.
    pub fn as_str(self) -> &'static str {
        match self {
            PrSizeLabel::Xs => "XS",
            PrSizeLabel::S => "S",
            PrSizeLabel::M => "M",
            PrSizeLabel::L => "L",
            PrSizeLabel::Xl => "XL",
            PrSizeLabel::Xxl => "XXL",
        }
    }

    /// The group header name (`PR_SIZE_DISPLAY`).
    pub fn display_name(self) -> &'static str {
        match self {
            PrSizeLabel::Xs => "Extra Small",
            PrSizeLabel::S => "Small",
            PrSizeLabel::M => "Medium",
            PrSizeLabel::L => "Large",
            PrSizeLabel::Xl => "Extra Large",
            PrSizeLabel::Xxl => "Extra Extra Large",
        }
    }
}

/// Exclusive upper bounds of each bucket, stored as `pr_size_thresholds`
/// (`{"xs":10,"s":50,"m":200,"l":500,"xl":1000}`). All five fields are required, as the
/// TS loader checks each is a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrSizeThresholds {
    pub xs: i64,
    pub s: i64,
    pub m: i64,
    pub l: i64,
    pub xl: i64,
}

impl Default for PrSizeThresholds {
    fn default() -> Self {
        Self {
            xs: 10,
            s: 50,
            m: 200,
            l: 500,
            xl: 1000,
        }
    }
}

impl PrSizeThresholds {
    /// The bucket for a PR's line counts (`getPRSizeLabel`).
    pub fn label(&self, additions: i64, deletions: i64) -> PrSizeLabel {
        let total = additions + deletions;
        if total < self.xs {
            PrSizeLabel::Xs
        } else if total < self.s {
            PrSizeLabel::S
        } else if total < self.m {
            PrSizeLabel::M
        } else if total < self.l {
            PrSizeLabel::L
        } else if total < self.xl {
            PrSizeLabel::Xl
        } else {
            PrSizeLabel::Xxl
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_use_exclusive_upper_bounds() {
        let t = PrSizeThresholds::default();
        let cases = [
            (0, 0, PrSizeLabel::Xs),
            (5, 4, PrSizeLabel::Xs),
            (5, 5, PrSizeLabel::S),
            (49, 0, PrSizeLabel::S),
            (50, 0, PrSizeLabel::M),
            (100, 99, PrSizeLabel::M),
            (200, 0, PrSizeLabel::L),
            (499, 0, PrSizeLabel::L),
            (250, 250, PrSizeLabel::Xl),
            (999, 0, PrSizeLabel::Xl),
            (1000, 0, PrSizeLabel::Xxl),
            (90_000, 1, PrSizeLabel::Xxl),
        ];
        for (add, del, want) in cases {
            assert_eq!(t.label(add, del), want, "+{add} -{del}");
        }
    }

    #[test]
    fn custom_thresholds() {
        let t = PrSizeThresholds {
            xs: 1,
            s: 2,
            m: 3,
            l: 4,
            xl: 5,
        };
        let labels: Vec<&str> = (0..6).map(|n| t.label(n, 0).as_str()).collect();
        assert_eq!(labels, ["XS", "S", "M", "L", "XL", "XXL"]);
        assert_eq!(PrSizeLabel::Xxl.display_name(), "Extra Extra Large");
    }
}
