// Type-1 clones: textually identical function bodies under different names.
// The detector should report these as a clone pair with Jaccard similarity
// of 1.0 once identifier-as-name is normalized out.

pub fn sum_positive_a(values: &[i64]) -> i64 {
    let mut total: i64 = 0;
    for v in values {
        if *v > 0 {
            total += *v;
        }
    }
    total
}

pub fn sum_positive_b(values: &[i64]) -> i64 {
    let mut total: i64 = 0;
    for v in values {
        if *v > 0 {
            total += *v;
        }
    }
    total
}
