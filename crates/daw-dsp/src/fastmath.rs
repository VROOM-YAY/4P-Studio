//! Branch-light replacements for libm calls that sit in per-sample voice loops.
//!
//! On the `x86_64-pc-windows-gnu` target `sinf` / `tanhf` / `fmodf` are comparatively slow
//! library calls; with several oscillators per voice they dominated the audio thread.

use std::f32::consts::TAU;

/// Wraps any finite phase into `[0, 1)` using a truncating cast instead of a float modulo.
#[inline]
pub fn wrap01(x: f32) -> f32 {
    let mut w = x - (x as i32) as f32;
    if w < 0.0 {
        w += 1.0;
    }
    // Rounding can land exactly on 1.0; non-finite / huge inputs fall back to 0.
    if (0.0..1.0).contains(&w) {
        w
    } else {
        0.0
    }
}

/// `sin(2*pi*p)` for a phase `p` in `[0, 1)` (other values are wrapped first).
/// Odd 9th-order polynomial on the folded quarter wave, max error below 5e-6 (-106 dB).
#[inline]
pub fn sin_cycle(p: f32) -> f32 {
    let p = if (0.0..1.0).contains(&p) { p } else { wrap01(p) };
    // sin(2*pi*p) == -sin(2*pi*x) with x = p - 0.5 in [-0.5, 0.5)
    let mut x = p - 0.5;
    if x > 0.25 {
        x = 0.5 - x;
    } else if x < -0.25 {
        x = -0.5 - x;
    }
    let t = x * TAU; // [-pi/2, pi/2]
    let t2 = t * t;
    let poly = t
        * (1.0
            + t2 * (-1.0 / 6.0
                + t2 * (1.0 / 120.0 + t2 * (-1.0 / 5_040.0 + t2 * (1.0 / 362_880.0)))));
    (-poly).clamp(-1.0, 1.0)
}

/// Rational `tanh` approximation (continued-fraction form): error below 2e-4 for `|x| <= 2`,
/// clamped at `|x| = 3` where tanh is already within 0.5% of its limit.
#[inline]
pub fn fast_tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    let x2 = x * x;
    (x * (945.0 + x2 * (105.0 + x2))) / (945.0 + x2 * (420.0 + x2 * 15.0))
}

/// `e^x` without the libm call: `2^n * e^z` with a 5th-order polynomial on the reduced range.
/// Relative error below 3e-6 for `|x| < 10` (2e-5 worst case); inputs are clamped to the range where the result is a normal
/// `f32` (roughly `-87..=87`), so very negative inputs return a tiny positive value.
#[inline]
pub fn fast_exp(x: f32) -> f32 {
    const LOG2_E: f32 = std::f32::consts::LOG2_E;
    const LN_2: f32 = std::f32::consts::LN_2;
    let y = if x.is_finite() { (x * LOG2_E).clamp(-126.0, 126.0) } else if x > 0.0 { 126.0 } else { -126.0 };
    // Round to nearest with a truncating cast (the bias keeps the operand positive).
    let n = (y + 127.5) as i32 - 127;
    let z = (y - n as f32) * LN_2; // [-0.347, 0.347]
    let p = 1.0
        + z * (1.0 + z * (0.5 + z * (1.0 / 6.0 + z * (1.0 / 24.0 + z * (1.0 / 120.0)))));
    f32::from_bits(((n + 127) as u32) << 23) * p
}

/// Natural logarithm of a positive, finite, normal `f32` without the libm call
/// (absolute error below 1e-6). Non-positive / subnormal inputs return a large negative value.
#[inline]
pub fn fast_ln(x: f32) -> f32 {
    if !(x >= f32::MIN_POSITIVE) || !x.is_finite() {
        return if x > 0.0 && x.is_infinite() { 88.0 } else { -87.0 };
    }
    let bits = x.to_bits();
    let mut e = ((bits >> 23) & 0xff) as i32 - 127;
    let mut m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000); // [1, 2)
    if m > std::f32::consts::SQRT_2 {
        m *= 0.5;
        e += 1;
    }
    let t = (m - 1.0) / (m + 1.0); // |t| <= 0.1716
    let t2 = t * t;
    let ln_m = 2.0 * t * (1.0 + t2 * (1.0 / 3.0 + t2 * (1.0 / 5.0 + t2 * (1.0 / 7.0))));
    e as f32 * std::f32::consts::LN_2 + ln_m
}

/// `20 * log10(x)` for a positive linear amplitude (see [`fast_ln`]).
#[inline]
pub fn fast_linear_to_db(x: f32) -> f32 {
    fast_ln(x) * (20.0 / std::f32::consts::LN_10)
}

/// `10^(db / 20)` (see [`fast_exp`]).
#[inline]
pub fn fast_db_to_linear(db: f32) -> f32 {
    fast_exp(db * (std::f32::consts::LN_10 / 20.0))
}

/// `tanh(x)` through [`fast_exp`]: absolute error below 1e-5 over the whole range, so it can
/// stand in for the libm call inside effect loops without changing the sound.
#[inline]
pub fn tanh_precise(x: f32) -> f32 {
    if !x.is_finite() {
        return if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 };
    }
    let a = x.abs().min(10.0);
    // tanh(a) = (1 - e^-2a) / (1 + e^-2a); small inputs use the series to avoid cancellation.
    let t = if a < 0.04 {
        a * (1.0 - a * a * (1.0 / 3.0))
    } else {
        let e = fast_exp(-2.0 * a);
        (1.0 - e) / (1.0 + e)
    };
    if x < 0.0 { -t } else { t }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_exp_ln_tanh_match_libm() {
        for i in -8000..=8000 {
            let x = i as f32 * 0.01;
            let (a, b) = (fast_exp(x), x.exp());
            assert!((a - b).abs() <= b * 2.0e-5, "exp x={x} {a} {b}");
        }
        for i in 1..20_000 {
            let x = i as f32 * 0.000_37;
            assert!((fast_ln(x) - x.ln()).abs() < 2.0e-6, "ln x={x}");
            assert!((fast_linear_to_db(x) - 20.0 * x.log10()).abs() < 2.0e-5, "db x={x}");
        }
        for db in [-90.0_f32, -24.0, -6.0, 0.0, 3.0, 12.0] {
            let e = 10.0_f32.powf(db / 20.0);
            assert!((fast_db_to_linear(db) - e).abs() <= e * 1.0e-5);
        }
        for i in -6000..=6000 {
            let x = i as f32 * 0.002;
            assert!((tanh_precise(x) - x.tanh()).abs() < 1.0e-5, "tanh x={x}");
        }
        assert_eq!(tanh_precise(f32::NAN), 0.0);
        assert!(fast_exp(-1000.0) < 1.0e-30 && fast_exp(-1000.0) >= 0.0);
    }

    #[test]
    fn wrap01_matches_rem_euclid() {
        for i in -4000..4000 {
            let x = i as f32 * 0.001_7;
            let w = wrap01(x);
            assert!((0.0..1.0).contains(&w));
            let expected = x.rem_euclid(1.0);
            let diff = (w - expected).abs();
            assert!(diff < 1.0e-5 || (diff - 1.0).abs() < 1.0e-5, "x={x} w={w} e={expected}");
        }
        assert_eq!(wrap01(f32::NAN), 0.0);
        assert_eq!(wrap01(f32::INFINITY), 0.0);
    }

    #[test]
    fn sin_cycle_matches_libm() {
        for i in 0..10_000 {
            let p = i as f32 / 10_000.0;
            assert!((sin_cycle(p) - (p * TAU).sin()).abs() < 1.0e-5, "p={p}");
        }
        assert!((sin_cycle(1.25) - 1.0).abs() < 1.0e-5);
        assert!((sin_cycle(-0.25) + 1.0).abs() < 1.0e-5);
    }

    #[test]
    fn fast_tanh_matches_libm() {
        for i in 0..=4000 {
            let x = -2.0 + i as f32 * 0.001;
            assert!((fast_tanh(x) - x.tanh()).abs() < 2.0e-4, "x={x}");
        }
        for x in [-10.0_f32, -3.0, 3.0, 10.0] {
            assert!((fast_tanh(x) - x.tanh()).abs() < 6.0e-3);
        }
    }
}
