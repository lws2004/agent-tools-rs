//! 本地 gateway 的 JSON POST 封装（复用 ureq，只做状态码/正文提取）。

use std::time::Duration;
use ureq::Agent;

pub struct Response {
    pub status: u16,
    pub body: String,
}

pub fn post_json(url: &str, body: &str, timeout_s: f64) -> Result<Response, String> {
    let timeout = Duration::from_secs_f64(timeout_s.max(0.1));
    let config = Agent::config_builder()
        .timeout_global(Some(timeout))
        // 与 Python urllib 一致：HTTP 4xx/5xx 作为状态码返回，由调用方决定是否重试。
        .http_status_as_error(false)
        .build();
    let agent: Agent = config.into();
    let mut resp = agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(body)
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    Ok(Response { status, body })
}
