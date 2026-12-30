//! 摘录通知文案：折叠后的替换文本，告诉模型原文在哪、怎么取回、本段怎么裁的。
//!
//! 两侧共用同一条信息骨架，宿主只填「怎么取回」这一项（freehand 是侧车文件路径，
//! dsh 是可调用的工具句柄）。文案吸收两边各自的长处：
//! - 给出可执行的取回写法（dsh）：照抄就能回取，不用猜工具签名；
//! - 标明无损与裁剪模式（dsh）：原文完整落盘，折叠不丢信息；
//! - 量化信息（tokens/chars/行数与形态草图）：一眼判断值不值得回取；
//! - 提醒「不要假设内容仍在主上下文」（freehand）：压缩后这类假设最容易让模型漏读。

use crate::sketch::shape_sketch;

/// 折叠通知的开头标记（宿主用它识别「已折叠」的输出，避免重复折叠）。
pub const FOLD_MARKER: &str = "[已折叠：";
/// 旧版通知开头（历史 transcript 里已存在的折叠输出仍需被识别）。
pub const LEGACY_FOLD_MARKER: &str = "[完整工具输出已保存：";

/// 文本是否已被折叠（当前或旧版标记）。
pub fn is_folded_text(text: &str) -> bool {
    text.contains(FOLD_MARKER) || text.contains(LEGACY_FOLD_MARKER)
}

/// 折叠模式，决定正文如何裁剪。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FoldMode {
    /// 只留头部。
    Head,
    /// 头尾各留一段（报错/结论常在尾部）。
    HeadTail,
    /// 文档骨架（frontmatter + 标题 + 首段）。
    Skeleton,
}

impl FoldMode {
    /// 中文标签，写进通知里让模型知道被裁成了什么形态。
    pub fn label(self) -> &'static str {
        match self {
            FoldMode::Head => "头部保留",
            FoldMode::HeadTail => "头尾保留",
            FoldMode::Skeleton => "结构骨架",
        }
    }
}

/// 一次折叠对外通知所需的量化信息。
#[derive(Clone, Debug, Default)]
pub struct FoldNotice {
    /// 原文 token 数（按宿主自己的计价口径）。
    pub tokens: i64,
    /// 原文字符数。
    pub chars: i64,
    /// 折叠模式。
    pub mode: Option<FoldMode>,
    /// 宿主侧的回取写法（可直接照抄）：如 `snap_retrieve("abc")` 或 `读 tool_sidecars/x.txt`。
    pub retrieve: String,
    /// 是否为重复内容（原文与已落盘内容相同，折叠成一句引用）。
    pub duplicate: bool,
    /// 现成的形态草图文本；None 时按原文现算。
    pub sketch: Option<String>,
}

impl FoldNotice {
    /// 生成通知文本（单行，方括号包裹）。
    pub fn render(&self, original_text: &str) -> String {
        if self.duplicate {
            return format!(
                "[已折叠：{} tokens / {} chars，与已落盘原文重复（无损）。{}；不要重跑命令。]",
                self.tokens, self.chars, self.retrieve
            );
        }
        let sketch = self
            .sketch
            .clone()
            .unwrap_or_else(|| shape_sketch(original_text));
        let mode = self.mode.unwrap_or(FoldMode::Head).label();
        format!(
            "[已折叠：{} tokens / {} chars / {sketch}；{mode}，无损。{}；不要重跑命令、不要假设内容仍在主上下文。]",
            self.tokens, self.chars, self.retrieve
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_carries_quantities_mode_and_retrieve() {
        let n = FoldNotice {
            tokens: 1000,
            chars: 3500,
            mode: Some(FoldMode::Head),
            retrieve: "读 tool_sidecars/t.00001.c1.txt".to_string(),
            duplicate: false,
            sketch: None,
        };
        let out = n.render("a\nb\nc\n");
        assert!(out.contains("1000 tokens / 3500 chars"), "{out}");
        assert!(out.contains("4 行"), "{out}");
        assert!(out.contains("头部保留"), "{out}");
        assert!(out.contains("无损"), "{out}");
        assert!(out.contains("读 tool_sidecars/t.00001.c1.txt"), "{out}");
        assert!(out.contains("不要假设内容仍在主上下文"), "{out}");
        assert!(is_folded_text(&out));
    }

    #[test]
    fn duplicate_notice_is_short_reference() {
        let n = FoldNotice {
            tokens: 900,
            chars: 3000,
            mode: None,
            retrieve: "snap_retrieve(\"abcdef123456\")".to_string(),
            duplicate: true,
            sketch: None,
        };
        let out = n.render("ignored");
        assert!(out.contains("与已落盘原文重复"), "{out}");
        assert!(out.contains("snap_retrieve(\"abcdef123456\")"), "{out}");
        assert!(!out.contains("行"), "{out}");
        assert!(is_folded_text(&out));
    }

    #[test]
    fn legacy_marker_still_detected() {
        assert!(is_folded_text("[完整工具输出已保存：x；1 行；9 chars。]"));
        assert!(!is_folded_text("普通输出"));
    }
}
