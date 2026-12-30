//! 内容块识别：图片块类型词表与「内联图片」判定（跨宿主共用）。
//!
//! 两侧都按块类型识别图片：freehand 在计价时把图片块换成定长占位（不把 base64 当文本），
//! dsh 把内联图片块换成宿主 attachment 引用再计价。词表与「什么算内联」是同一套规则。

/// 图片内容块的 `type` 取值（freehand 计价占位用这套词表）。
pub const IMAGE_PART_TYPES: [&str; 4] = ["input_image", "image", "image_url", "output_image"];

/// 块的 `type` 是否属于图片类型。
pub fn is_image_part_type(kind: &str) -> bool {
    IMAGE_PART_TYPES.contains(&kind)
}

/// 是否「内联图片」块（带内联载荷、尚未转成附件引用）。
///
/// `input_image` / `image_url` 一律算内联；`image` 只有带内联载荷且不是已归档的
/// attachment 引用时才算（dsh 的 `isInlineImageBlock` 即此规则）。
pub fn is_inline_image_part(kind: &str, has_attachment: bool, has_inline_payload: bool) -> bool {
    match kind {
        "input_image" | "image_url" => true,
        "image" => !has_attachment && has_inline_payload,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_types_are_recognised() {
        assert!(is_image_part_type("input_image"));
        assert!(is_image_part_type("output_image"));
        assert!(!is_image_part_type("text"));
    }

    #[test]
    fn inline_image_rule_matches_host_behaviour() {
        assert!(is_inline_image_part("input_image", false, false));
        assert!(is_inline_image_part("image_url", true, false));
        assert!(is_inline_image_part("image", false, true));
        assert!(!is_inline_image_part("image", true, true));
        assert!(!is_inline_image_part("image", false, false));
        assert!(!is_inline_image_part("text", false, true));
    }
}
