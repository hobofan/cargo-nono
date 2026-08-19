extern crate assert_cmd;

use assert_cmd::prelude::*;
use std::process::Command;

#[test]
fn it_fails_with_exit_code_1_for_uncfg_use_std() {
    // Should inot fail
    Command::cargo_bin(env!("CARGO_PKG_NAME"))
        .unwrap()
        .arg("check")
        .current_dir("./tests/detect_cfg_std_use")
        .assert()
        .code(0);
}
