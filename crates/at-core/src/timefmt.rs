//! 时间戳格式：与原 Python `time.strftime("%Y-%m-%dT%H:%M:%S")`（本地时区）一致。

pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}
