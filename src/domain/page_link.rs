use super::model::PageId;

const PREFIX: &str = "noteon://page/";

pub fn url(page: impl std::fmt::Display) -> String {
    format!("{PREFIX}{page}")
}

pub fn parse(url: &str) -> Option<PageId> {
    let target = url.trim().strip_prefix(PREFIX)?;
    if !target.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    target.parse().ok().filter(|&id| id > 0)
}
