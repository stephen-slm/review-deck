//! PR size badge colours (`PR_SIZE_BADGE_STYLES` in `frontend/src/lib/prSizes.ts`).

use gpui::{Hsla, rgb, rgba};
use review_deck_core::services::PrSizeLabel;

/// Background and text colour of a size badge on a light or dark theme.
pub fn badge_colors(label: PrSizeLabel, dark: bool) -> (Hsla, Hsla) {
    // Tailwind's light `bg-*-100/200 text-*-800/900` and dark `bg-*-800/900 at 60-70% text-*-100/200`.
    let (bg, fg): (u32, u32) = match (label, dark) {
        (PrSizeLabel::Xs, false) => (0xe2e8f0ff, 0x1e293b),
        (PrSizeLabel::Xs, true) => (0x1e293bb3, 0xe2e8f0),
        (PrSizeLabel::S, false) => (0xd1fae5ff, 0x065f46),
        (PrSizeLabel::S, true) => (0x064e3b99, 0xa7f3d0),
        (PrSizeLabel::M, false) => (0xfef3c7ff, 0x92400e),
        (PrSizeLabel::M, true) => (0x78350f99, 0xfde68a),
        (PrSizeLabel::L, false) => (0xffedd5ff, 0x9a3412),
        (PrSizeLabel::L, true) => (0x7c2d1299, 0xfed7aa),
        (PrSizeLabel::Xl, false) => (0xfee2e2ff, 0x991b1b),
        (PrSizeLabel::Xl, true) => (0x7f1d1d99, 0xfecaca),
        (PrSizeLabel::Xxl, false) => (0xfecacaff, 0x7f1d1d),
        (PrSizeLabel::Xxl, true) => (0x991b1bb3, 0xfee2e2),
    };
    (rgba(bg).into(), rgb(fg).into())
}
