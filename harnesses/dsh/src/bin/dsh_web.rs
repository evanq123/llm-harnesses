fn main() {
    let mut args = vec!["web".to_string()];
    args.extend(std::env::args().skip(1));
    harness_core::run_main(|| dsh_harness::run(&args));
}
