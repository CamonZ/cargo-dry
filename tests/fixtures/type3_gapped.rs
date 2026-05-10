// Type-3 clones: shared skeleton (a guarded accumulator loop) with
// added, removed, or reordered statements. These are the cases that
// token-equality and exact-fingerprint detectors miss but the
// set-Jaccard step is designed to catch.
//
// All three functions share the same dominant subtree set:
//   - let-binding of an accumulator
//   - for-loop over the slice argument
//   - if-guard on the element
//   - compound-assign into the accumulator
//   - terminal expression returning the accumulator
//
// Pairwise Jaccard on subtree fingerprints should land in roughly the
// 0.85–0.9 range, above the default 0.82 threshold.

pub fn base(values: &[i64]) -> i64 {
    let mut acc: i64 = 0;
    for v in values {
        if *v > 0 {
            acc += *v;
        }
    }
    acc
}

pub fn with_log(values: &[i64]) -> i64 {
    let mut acc: i64 = 0;
    let count = values.len();
    for v in values {
        if *v > 0 {
            acc += *v;
        }
    }
    let _ = count;
    acc
}

pub fn reordered(values: &[i64]) -> i64 {
    let mut acc: i64 = 0;
    let mut seen: usize = 0;
    for v in values {
        seen += 1;
        if *v > 0 {
            acc += *v;
        }
    }
    let _ = seen;
    acc
}
