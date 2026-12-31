//! Native visualizer bars pushed from Android's `Visualizer` audio effect (10 Hz).
//! On desktop the visualizer is drawn by `assets/fx.js` from the Web Audio analyser.

use dioxus::prelude::*;

/// Number of spectrum bars rendered on mobile.
pub const BARS: usize = 28;

/// Latest normalized spectrum values (0..1). Empty while no native capture is running.
pub static BARS_DATA: GlobalSignal<Vec<f32>> = Signal::global(Vec::new);

/// Normalize raw magnitudes into `BARS` values, applying per-frame decay for a smooth look.
pub fn to_bars(magnitudes: &[f32], previous: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0f32; BARS];
    if magnitudes.is_empty() {
        return out;
    }
    let n = magnitudes.len();
    for (i, slot) in out.iter_mut().enumerate() {
        // Log-ish grouping: more bins in the low/mid range where music energy lives.
        let lo = ((i as f32 / BARS as f32).powf(1.7) * n as f32) as usize;
        let hi = ((((i + 1) as f32 / BARS as f32).powf(1.7) * n as f32) as usize).max(lo + 1);
        let hi = hi.min(n);
        let peak = magnitudes[lo.min(n - 1)..hi]
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        let level = (peak * 3.2).sqrt().clamp(0.0, 1.0);
        let prev = previous.get(i).copied().unwrap_or(0.0);
        *slot = if level > prev {
            level
        } else {
            (prev * 0.78 + level * 0.22).max(level)
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_are_clamped_and_keep_a_smooth_tail() {
        let mut mags = vec![0.0f32; 64];
        mags[0] = 1.0;
        mags[63] = 0.5;
        let a = to_bars(&mags, &[]);
        assert_eq!(a.len(), BARS);
        assert!(a.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(a[0] > 0.0);
        let empty = vec![0.0f32; 64];
        let b = to_bars(&empty, &a);
        assert!(b[0] < a[0] && b[0] > 0.0);
    }
}
