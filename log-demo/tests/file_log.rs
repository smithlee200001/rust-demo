//! 从库调用方验证 FileLog 写入临时目录后可观察到的文件内容、权限和解密结果。
use age::{secrecy::SecretString, x25519};
use log_demo::file_log::{FileLog, Mode};
use std::{
    fs,
    io::{self, Read},
};

/// 验证明文日志的脱敏、换行转义和重复创建时的内容保护，并在 Unix 上检查访问权限。
#[test]
fn plain_masks_optional_and_never_overwrites() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("demo.log");
    let mut log = FileLog::create(&path, Mode::Plain, true)?;
    log.append("open /home/alice/data\r\nnext")?;
    log.finish()?;
    assert_eq!(
        fs::read_to_string(&path)?,
        "open /home/***/data\\r\\nnext\n"
    );
    assert_eq!(
        FileLog::create(&path, Mode::Plain, false)
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::AlreadyExists)
    );
    assert_eq!(
        fs::read_to_string(&path)?,
        "open /home/***/data\\r\\nnext\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o077, 0);
    }
    Ok(())
}

/// 分别使用测试口令和临时密钥解密文件，核对两种加密模式落盘前都已完成脱敏。
#[test]
fn both_encrypted_modes_round_trip_redaction() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let key = x25519::Identity::generate();
    let passphrase = SecretString::from("synthetic test phrase only".to_owned());
    let pass_identity = age::scrypt::Identity::new(passphrase.clone());
    for (name, mode, identity) in [
        (
            "recipient",
            Mode::Asymmetric(key.to_public()),
            &key as &dyn age::Identity,
        ),
        (
            "passphrase",
            Mode::Symmetric(passphrase),
            &pass_identity as &dyn age::Identity,
        ),
    ] {
        let path = dir.path().join(name);
        let mut log = FileLog::create(&path, mode, true)?;
        log.append("fixture at /Users/alice/files")?;
        log.finish()?;
        let encrypted = fs::read(path)?;
        assert!(encrypted.starts_with(b"age-encryption.org/v1\n"));
        assert!(!encrypted.windows(b"alice".len()).any(|w| w == b"alice"));
        let mut clear = String::new();
        age::Decryptor::new(&encrypted[..])?
            .decrypt(std::iter::once(identity))?
            .read_to_string(&mut clear)?;
        assert_eq!(clear, "fixture at /Users/***/files\n");
    }
    Ok(())
}

/// 先用错误密钥解密，再翻转密文末字节并用正确密钥读取，分别验证两种失败情形。
#[test]
fn wrong_key_and_modified_final_chunk_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("demo.age");
    let key = x25519::Identity::generate();
    let mut log = FileLog::create(&path, Mode::Asymmetric(key.to_public()), false)?;
    log.append("a synthetic log")?;
    log.finish()?;
    let mut bytes = fs::read(path)?;
    let wrong = x25519::Identity::generate();
    assert!(
        age::Decryptor::new(&bytes[..])?
            .decrypt(std::iter::once(&wrong as &dyn age::Identity))
            .is_err()
    );
    *bytes.last_mut().ok_or("Missing age stream")? ^= 1;
    assert!(
        age::Decryptor::new(&bytes[..])?
            .decrypt(std::iter::once(&key as &dyn age::Identity))?
            .read_to_end(&mut Vec::new())
            .is_err()
    );
    Ok(())
}
