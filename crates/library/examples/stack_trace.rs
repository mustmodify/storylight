//! Why is a frame in a stack, or not (#1026)? Prints each decision of the two clustering passes for one folder, read-only (fingerprints
//! come from, and go to, the signature cache, as a scan's do): the distances a frame was judged by and what was decided.
//!
//! Run it with the test script's `example` form: `scripts\test.ps1 example stack_trace -p storylight-library --release -- FOLDER [FROM_HH:MM TO_HH:MM]`.
//! With a time window only the lines of frames captured in it are printed (the stacks, last, are all printed).

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.first() else {
        eprintln!("usage: stack_trace FOLDER [FROM_HH:MM TO_HH:MM]");
        std::process::exit(2);
    };
    let window = (args.get(1), args.get(2));
    for line in storylight_library::stack_trace_probe(dir) {
        let keep = match window {
            (Some(a), Some(b)) if line.starts_with("pass1") => line.split_whitespace().nth(3).map(|t| t >= a.as_str() && t <= b.as_str()).unwrap_or(true),
            (Some(_), Some(_)) if line.starts_with("pass2") => false,
            _ => true,
        };
        if keep {
            println!("{line}");
        }
    }
}
