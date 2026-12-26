//! 内置输出封装自检。

use super::*;
use crate::stage::{shell_cd_prefix, with_cwd};
use crate::transport::spill_filter;
pub(crate) fn selftest() -> i32 {
    let prefix = shell_cd_prefix("/tmp/x y");
    if !prefix.starts_with("cd ") || !prefix.ends_with(" && ") {
        return die("selftest: cwd prefix malformed");
    }
    if with_cwd(&prefix, "echo hi") != format!("{prefix}echo hi") {
        return die("selftest: with_cwd failed");
    }
    let small = spill_filter("hello\n", 1000, "ctx_execute");
    if small != "hello\n" {
        return die("selftest: small output passthrough failed");
    }
    let big: String = (1..=200).map(|i| format!("{i}\n")).collect();
    let large = spill_filter(&big, 20, "ctx_execute");
    if !(large.contains("[fhctx] Output was")
        && large.contains("Full output saved to")
        && large.contains("--- head ---"))
    {
        return die("selftest: large output spill failed");
    }
    if large.contains("indexed for `fhctx search`") {
        return die("selftest: stale auto-index hint");
    }
    println!("fhctx selftest passed");
    0
}
