mod files;
mod fuzz;
mod list;
mod report;
mod rng;
mod scaling;
mod stack;

#[macro_export]
macro_rules! tests_dir {
    () => {
        ::std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
    };
}

pub use files::files;
pub use fuzz::{env_iters, run_mutations};
pub use list::{
    blessing, check_list, check_list_checked, check_list_checked_with, check_list_with, read_list,
};
pub use report::{Report, catch};
pub use rng::{Random, Rng, StarRng};
pub use scaling::{ATTEMPTS, BOUND, assert_linear};
pub use stack::{with_big_stack, with_deep_stack, with_stack};
