//! 从命令行入口验证案例输出，允许临时目录所在卷采用不同的大小写规则。

use std::process::Command;

/// 始终检查路径比较和缺失文件，大小写查询则接受当前卷返回的实际绝对路径或未命中。
#[test]
fn shows_comparisons_and_lookup_results() {
    let output = Command::new(env!("CARGO_BIN_EXE_path-demo"))
        .output()
        .expect("Failed to run path demo");
    assert!(output.status.success(), "Demo failed: {:?}", output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "Foo.txt == foo.txt: false",
        "ASCII-only comparison: true",
        "a/./b// == a/b: true",
        "a/../b == b: false",
        "~/Foo.txt is relative: true",
        "Joining absolute path replaces base: true",
        "Canonical missing.txt: not found",
    ] {
        assert!(
            stdout.lines().any(|line| line == expected),
            "Missing output: {expected}"
        );
    }
    let lookup = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Canonical Foo.txt: "))
        .expect("Missing mixed-case lookup");
    assert!(lookup == "not found" || std::path::Path::new(lookup).is_absolute());
}
