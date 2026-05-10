// Fixture exercising the `#[cfg(test)]` skip in `collect::walk_items`.
// One production function lives at the top of the file; an inline test
// module contains two functions that would otherwise look like a Type-1
// clone pair. The collector must yield only the production function.

pub fn production_only(values: &[i64]) -> i64 {
    let mut total: i64 = 0;
    for v in values {
        if *v > 0 {
            total += *v;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    pub fn would_cluster_a(values: &[i64]) -> i64 {
        let mut total: i64 = 0;
        for v in values {
            if *v > 0 {
                total += *v;
            }
        }
        total
    }

    pub fn would_cluster_b(values: &[i64]) -> i64 {
        let mut total: i64 = 0;
        for v in values {
            if *v > 0 {
                total += *v;
            }
        }
        total
    }
}
