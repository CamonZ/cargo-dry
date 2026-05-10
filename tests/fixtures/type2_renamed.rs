// Type-2 clones: identical AST shape but with different identifiers,
// parameter names, and literal values. After identifier/literal
// normalization these should fingerprint the same.
//
// `scale_vec` and `shift_arr` are a free-function pair.
// `tally_free` and `Counter::tally` are a free-function / impl-method pair
// — included to confirm `collect::candidates_from_file` extracts impl
// methods alongside top-level fns.

pub fn scale_vec(input: &[i32], factor: i32) -> Vec<i32> {
    let mut output: Vec<i32> = Vec::with_capacity(input.len());
    for item in input {
        let scaled = item * factor + 1;
        output.push(scaled);
    }
    output
}

pub fn shift_arr(numbers: &[i32], delta: i32) -> Vec<i32> {
    let mut result: Vec<i32> = Vec::with_capacity(numbers.len());
    for n in numbers {
        let moved = n * delta + 7;
        result.push(moved);
    }
    result
}

pub fn tally_free(events: &[u32], cutoff: u32) -> u32 {
    let mut hits: u32 = 0;
    for e in events {
        if *e >= cutoff {
            hits += 1;
        }
    }
    hits
}

pub struct Counter {
    pub threshold: u32,
}

impl Counter {
    pub fn tally(&self, samples: &[u32]) -> u32 {
        let mut found: u32 = 0;
        for s in samples {
            if *s >= self.threshold {
                found += 1;
            }
        }
        found
    }
}
