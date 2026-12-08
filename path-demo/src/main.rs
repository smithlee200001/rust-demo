//! 通过具体输入演示路径组件比较、路径拼接以及文件系统查找的区别。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// 打印路径比较结果。这些操作只读取路径本身，示例中的文件可以不存在。
fn show_comparisons() {
    let upper = PathBuf::from("Foo.txt");
    let lower = PathBuf::from("foo.txt");
    println!("Foo.txt == foo.txt: {}", upper == lower);
    // 比较整个 OsStr 的拼写时，可以忽略 ASCII 大小写；非 ASCII 字符仍逐字比较。
    println!(
        "ASCII-only comparison: {}",
        upper.as_os_str().eq_ignore_ascii_case(lower.as_os_str())
    );

    // 组件比较会跳过中间的点和重复分隔符，但保留可能跨越符号链接的双点。
    println!(
        "a/./b// == a/b: {}",
        Path::new("a/./b//") == Path::new("a/b")
    );
    println!("a/../b == b: {}", Path::new("a/../b") == Path::new("b"));
    println!(
        "~/Foo.txt is relative: {}",
        Path::new("~/Foo.txt").is_relative()
    );
}

/// 在独立临时目录中创建小写文件名，展示当前文件系统实际返回的路径。
/// 临时目录创建、文件写入或查询发生非预期错误时，向调用者返回 I/O 错误。
fn main() -> io::Result<()> {
    show_comparisons();
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("foo.txt");
    fs::write(&file, b"demo")?;
    let absolute = file.canonicalize()?;
    // 使用平台生成的绝对路径，避免把 Unix 的根目录写法套用到 Windows。
    println!("Canonical foo.txt: {}", absolute.display());
    println!(
        "Joining absolute path replaces base: {}",
        Path::new("base").join(&absolute) == absolute
    );

    // 同一个目录中的不同拼写可能命中已创建的文件，也可能得到 NotFound。
    // 额外查询从未创建的名字，展示 canonicalize 对不存在目标的行为。
    for name in ["Foo.txt", "missing.txt"] {
        match temp.path().join(name).canonicalize() {
            Ok(path) => println!("Canonical {name}: {}", path.display()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                println!("Canonical {name}: not found")
            }
            Err(error) => return Err(error),
        }
    }
    temp.close()
}
