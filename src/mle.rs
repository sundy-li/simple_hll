//! Ertl's maximum likelihood estimator, section 4 of <https://arxiv.org/abs/1702.01284>.

pub(crate) fn estimate(histogram: &[u32; 64], m: u32, q: usize) -> f64 {
    let saturated = histogram[q + 1];
    let zeros = histogram[0];
    if zeros == m {
        return 0.0;
    }
    if saturated == m {
        return f64::INFINITY;
    }

    let ranks = &histogram[1..=q];
    let last = if saturated > 0 {
        q
    } else {
        ranks.iter().rposition(|&c| c != 0).unwrap() + 1
    };
    let ranks = &ranks[..last];
    let first = ranks.iter().position(|&c| c != 0).unwrap_or(last - 1);

    // Work in t = x / 2^last rather than x (cardinality per register). Scale
    // the precomputed linear term in (53) to match; saturated ranks contribute
    // only to h(), at the same argument as rank q.
    let scale = (1u64 << last) as f64;
    let weighted = ranks[first..]
        .iter()
        .fold(0.0, |sum, &c| sum * 2.0 + f64::from(c));
    let linear = f64::from(zeros) * scale + weighted;
    let nonlinear = weighted + f64::from(saturated);
    let target = f64::from(m - zeros);
    let mut lo = 0.0;
    let mut hi = (target / linear).ln_1p(); // (49)
    let mut t = if nonlinear <= 1.5 * linear {
        target / (linear + 0.5 * nonlinear) // (47)
    } else {
        target / nonlinear * (nonlinear / linear).ln_1p() // (46)
    };
    t = t.min(hi);
    let mut previous = (0.0, -target);
    let mut secant_steps = 8;

    loop {
        let mut h = if t <= 0.125 {
            // Taylor series (57), avoiding cancellation near zero.
            let t2 = t * t;
            0.5 * t - t2 * (1.0 / 12.0 - t2 * (1.0 / 720.0 - t2 / 30240.0))
        } else {
            1.0 - t / t.exp_m1()
        };
        let mut g = h * f64::from(ranks[last - 1] + saturated);
        let mut arg = t;
        for &c in ranks[first..last - 1].iter().rev() {
            // (56): derive h(2 * arg) from h(arg) without another exponential.
            let half = 0.5 * arg;
            let one_minus_h = 1.0 - h;
            h = (half + h * one_minus_h) / (half + one_minus_h);
            arg *= 2.0;
            g += h * f64::from(c);
        }
        let residual = (g + linear * t) - target;
        if residual < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
        // The slope is at least `linear`, so this bounds the relative error
        // of the solve even for nearly saturated sketches.
        const TOLERANCE: f64 = 1e-9;
        if residual.abs() <= TOLERANCE * linear * t || hi - lo <= TOLERANCE * t {
            return f64::from(m) * scale * t;
        }

        let next = t - residual * ((t - previous.0) / (residual - previous.1));
        previous = (t, residual);
        // Use bisection if secant stalls or steps out of the bracket.
        t = if secant_steps > 0 && lo < next && next < hi {
            secant_steps -= 1;
            next
        } else {
            lo + 0.5 * (hi - lo)
        };
    }
}
