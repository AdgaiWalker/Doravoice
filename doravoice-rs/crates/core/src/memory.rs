use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplacementKind {
    Exact,
    AliasContextual,
    AliasDirect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryReplacement {
    pub from: String,
    pub to: String,
    pub kind: ReplacementKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordEntry {
    pub term: String,
    pub pinyin: Vec<String>,
    pub aliases: Vec<String>,
    /// If non-empty, at least one of these tokens must appear in the utterance context
    /// before an ambiguous alias is allowed to fire.
    pub require_ctx: Vec<String>,
    /// Hard negative veto: if ANY of these tokens appear nearby/in the utterance, abstain.
    pub abstain_if: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExactRule {
    pub from: String,
    pub to: String,
    pub abstain_if: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSuggestion {
    pub id: String,
    pub from: String,
    pub to: String,
    pub count: u32,
    pub app: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryStore {
    pub hotwords: Vec<HotwordEntry>,
    pub exact_rules: Vec<ExactRule>,
    pub pending_suggestions: Vec<PendingSuggestion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Hotwords,
    ExactRules,
    Pending,
}

/// Traditional -> Simplified Chinese normalization powered by `fast2s` (3500+ chars & phrases).
pub fn to_simplified_zh(input: &str) -> String {
    fast2s::convert(input)
}

/// Extracts a concise `(from, to)` correction suggestion from a user edit observed
/// within 15 seconds after paste. Returns `None` for empty, identical, overly long,
/// punctuation-only, or secret-like edits.
pub fn extract_correction_suggestion(pasted: &str, observed: &str) -> Option<(String, String)> {
    let p_trim = pasted.trim();
    let o_trim = observed.trim();
    if p_trim.is_empty() || o_trim.is_empty() || p_trim == o_trim {
        return None;
    }
    if contains_secret_like(p_trim) || contains_secret_like(o_trim) {
        return None;
    }

    let p_chars: Vec<char> = p_trim.chars().collect();
    let o_chars: Vec<char> = o_trim.chars().collect();

    // If `observed` is a larger document buffer containing edited `pasted`,
    // try narrowing around a matching prefix/suffix anchor first.
    let target_o: &[char] = if o_chars.len() > p_chars.len() + 24 {
        let mut narrowed: Option<&[char]> = None;
        for anchor_len in [4usize, 3, 2] {
            if p_chars.len() < anchor_len {
                continue;
            }
            let p_prefix = &p_chars[..anchor_len];
            let p_suffix = &p_chars[p_chars.len() - anchor_len..];
            let start = o_chars
                .windows(anchor_len)
                .position(|w| w == p_prefix);
            let end = o_chars
                .windows(anchor_len)
                .rposition(|w| w == p_suffix)
                .map(|i| i + anchor_len);
            if let (Some(s), Some(e)) = (start, end) {
                if e > s && e - s <= p_chars.len() + 24 {
                    narrowed = Some(&o_chars[s..e]);
                    break;
                }
            }
        }
        match narrowed {
            Some(slice) => slice,
            None => return None,
        }
    } else {
        &o_chars
    };

    let mut pref = 0usize;
    let min_len = p_chars.len().min(target_o.len());
    while pref < min_len && p_chars[pref] == target_o[pref] {
        pref += 1;
    }

    let mut p_end = p_chars.len();
    let mut o_end = target_o.len();
    while p_end > pref && o_end > pref && p_chars[p_end - 1] == target_o[o_end - 1] {
        p_end -= 1;
        o_end -= 1;
    }

    let from_slice = &p_chars[pref..p_end];
    let to_slice = &target_o[pref..o_end];
    if from_slice.is_empty() || to_slice.is_empty() {
        return None;
    }
    if from_slice.len() > 16 || to_slice.len() > 16 {
        return None;
    }
    if from_slice.iter().all(|c| c.is_whitespace() || c.is_ascii_punctuation())
        && to_slice.iter().all(|c| c.is_whitespace() || c.is_ascii_punctuation())
    {
        return None;
    }

    let from_str: String = from_slice.iter().collect();
    let to_str: String = to_slice.iter().collect();
    let from_clean = from_str.trim();
    let to_clean = to_str.trim();
    if from_clean.is_empty()
        || to_clean.is_empty()
        || from_clean == to_clean
        || contains_secret_like(from_clean)
        || contains_secret_like(to_clean)
    {
        return None;
    }
    Some((from_clean.to_string(), to_clean.to_string()))
}

/// Normalize pinyin/fuzzy initials & finals for Chinese accent tolerance (e.g. n/l, zh/z, in/ing).
pub fn normalize_pinyin_fuzzy(s: &str) -> String {
    let mut out = s.trim().to_ascii_lowercase().replace(' ', "");
    for (from, to) in [
        ("zh", "z"),
        ("ch", "c"),
        ("sh", "s"),
        ("ing", "in"),
        ("eng", "en"),
        ("ang", "an"),
    ] {
        out = out.replace(from, to);
    }
    if out.starts_with('l') {
        out = format!("n{}", &out[1..]);
    }
    out
}

fn contains_secret_like(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("sk-")
        || lower.contains("ghp_")
        || lower.contains("aiza")
        || lower.contains("api_key=")
        || lower.contains("password=")
        || lower.contains("bearer ")
        || lower.contains("begin private key")
}

fn split_csv(val: &str) -> Vec<String> {
    val.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

impl MemoryStore {
    pub fn parse_markdown(md: &str) -> Self {
        let mut store = MemoryStore::default();
        let mut section = Section::None;

        for raw_line in md.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with("<!--") || contains_secret_like(line) {
                continue;
            }
            if line.starts_with("## ") {
                let heading = line.trim_start_matches("## ").trim().to_ascii_lowercase();
                section = if heading.starts_with("hotwords") {
                    Section::Hotwords
                } else if heading.starts_with("exact rules") {
                    Section::ExactRules
                } else if heading.starts_with("pending") {
                    Section::Pending
                } else {
                    Section::None
                };
                continue;
            }
            if !line.starts_with("- ") {
                continue;
            }
            let body = line.trim_start_matches("- ").trim();
            match section {
                Section::Hotwords => {
                    let parts: Vec<&str> = body.split('|').map(|p| p.trim()).collect();
                    let term = parts.first().copied().unwrap_or("").trim();
                    if term.is_empty() {
                        continue;
                    }
                    let mut entry = HotwordEntry {
                        term: term.to_string(),
                        pinyin: Vec::new(),
                        aliases: Vec::new(),
                        require_ctx: Vec::new(),
                        abstain_if: Vec::new(),
                    };
                    for p in &parts[1..] {
                        if let Some(rest) = p.strip_prefix("pinyin:") {
                            entry.pinyin = split_csv(rest);
                        } else if let Some(rest) = p.strip_prefix("aliases:") {
                            entry.aliases = split_csv(rest);
                        } else if let Some(rest) = p.strip_prefix("require_ctx:") {
                            entry.require_ctx = split_csv(rest);
                        } else if let Some(rest) = p.strip_prefix("abstain_if:") {
                            entry.abstain_if = split_csv(rest);
                        }
                    }
                    store.hotwords.push(entry);
                }
                Section::ExactRules => {
                    let parts: Vec<&str> = body.split('|').map(|p| p.trim()).collect();
                    if let Some((lhs, rhs)) = parts[0].split_once("=>") {
                        let from = lhs.trim();
                        let to = rhs.trim();
                        if !from.is_empty() && !to.is_empty() {
                            let mut abstain_if = Vec::new();
                            for p in &parts[1..] {
                                if let Some(rest) = p.strip_prefix("abstain_if:") {
                                    abstain_if = split_csv(rest);
                                }
                            }
                            store.exact_rules.push(ExactRule {
                                from: from.to_string(),
                                to: to.to_string(),
                                abstain_if,
                            });
                        }
                    }
                }
                Section::Pending => {
                    let cleaned = body.strip_prefix("[pending]").unwrap_or(body).trim();
                    let parts: Vec<&str> = cleaned.split('|').map(|p| p.trim()).collect();
                    if let Some((lhs, rhs)) = parts[0].split_once("=>") {
                        let from = lhs.trim().trim_matches('"');
                        let to = rhs.trim().trim_matches('"');
                        if from.is_empty() || to.is_empty() {
                            continue;
                        }
                        let mut count = 1u32;
                        let mut app = String::new();
                        let mut id = format!("sug_{}", store.pending_suggestions.len() + 1);
                        for p in &parts[1..] {
                            if let Some(rest) = p.strip_prefix("count:") {
                                count = rest.trim().parse().unwrap_or(1);
                            } else if let Some(rest) = p.strip_prefix("app:") {
                                app = rest.trim().to_string();
                            } else if let Some(rest) = p.strip_prefix("id:") {
                                id = rest.trim().to_string();
                            }
                        }
                        store.pending_suggestions.push(PendingSuggestion {
                            id,
                            from: from.to_string(),
                            to: to.to_string(),
                            count,
                            app,
                        });
                    }
                }
                Section::None => {}
            }
        }
        store
    }

    pub fn to_markdown(&self) -> String {
        let mut lines = vec!["# DoraVoice Personal Memory (memory.md)".to_string(), String::new()];
        lines.push("## Hotwords".to_string());
        for h in &self.hotwords {
            let mut segs = vec![h.term.clone()];
            if !h.pinyin.is_empty() {
                segs.push(format!("pinyin: {}", h.pinyin.join(",")));
            }
            if !h.aliases.is_empty() {
                segs.push(format!("aliases: {}", h.aliases.join(",")));
            }
            if !h.require_ctx.is_empty() {
                segs.push(format!("require_ctx: {}", h.require_ctx.join(",")));
            }
            if !h.abstain_if.is_empty() {
                segs.push(format!("abstain_if: {}", h.abstain_if.join(",")));
            }
            lines.push(format!("- {}", segs.join(" | ")));
        }
        lines.push(String::new());
        lines.push("## Exact Rules".to_string());
        for r in &self.exact_rules {
            let mut line = format!("- {} => {}", r.from, r.to);
            if !r.abstain_if.is_empty() {
                line.push_str(&format!(" | abstain_if: {}", r.abstain_if.join(",")));
            }
            lines.push(line);
        }
        lines.push(String::new());
        lines.push("## Pending Suggestions".to_string());
        for s in &self.pending_suggestions {
            lines.push(format!(
                "- [pending] \"{}\" => \"{}\" | count: {} | app: {} | id: {}",
                s.from, s.to, s.count, s.app, s.id
            ));
        }
        lines.push(String::new());
        lines.join("\n")
    }

    pub fn top_hotwords(&self, limit: usize) -> Vec<String> {
        self.hotwords.iter().take(limit).map(|h| h.term.clone()).collect()
    }

    /// Context-gated replacement:
    /// 1. Exact rules run longest-first (respecting abstain_if).
    /// 2. Hotword aliases run longest-first:
    ///    - hard veto if any `abstain_if` token is present in the utterance;
    ///    - if `require_ctx` is non-empty, require at least one positive context cue in the utterance
    ///      (excluding the alias substring itself!).
    pub fn apply(&self, input: &str) -> (String, Vec<MemoryReplacement>) {
        let mut text = input.to_string();
        let mut applied = Vec::new();
        let mut matched_ranges: HashSet<String> = HashSet::new();

        // 1. Exact rules (longest first)
        let mut rules: Vec<&ExactRule> = self.exact_rules.iter().collect();
        rules.sort_by_key(|r| std::cmp::Reverse(r.from.chars().count()));
        for rule in rules {
            if !text.contains(&rule.from) {
                continue;
            }
            let lower = text.to_lowercase();
            if rule.abstain_if.iter().any(|neg| lower.contains(&neg.to_lowercase())) {
                continue;
            }
            text = text.replace(&rule.from, &rule.to);
            matched_ranges.insert(rule.to.clone());
            applied.push(MemoryReplacement {
                from: rule.from.clone(),
                to: rule.to.clone(),
                kind: ReplacementKind::Exact,
            });
        }

        // 2. Hotword aliases (longest alias first)
        let mut alias_pairs: Vec<(&HotwordEntry, &str)> = Vec::new();
        for h in &self.hotwords {
            for a in &h.aliases {
                if !a.is_empty() && a != &h.term {
                    alias_pairs.push((h, a.as_str()));
                }
            }
        }
        alias_pairs.sort_by_key(|(_, a)| std::cmp::Reverse(a.chars().count()));

        for (entry, alias) in alias_pairs {
            if !text.contains(alias) {
                continue;
            }
            let lower = text.to_lowercase();
            // Hard veto on any negative cue in the utterance
            if entry
                .abstain_if
                .iter()
                .any(|neg| lower.contains(&neg.to_lowercase()))
            {
                continue;
            }
            // Context-gated check when require_ctx is specified
            let is_contextual = !entry.require_ctx.is_empty();
            if is_contextual {
                let ctx_source = lower.replace(&alias.to_lowercase(), " ");
                let hit = entry
                    .require_ctx
                    .iter()
                    .any(|pos| ctx_source.contains(&pos.to_lowercase()));
                if !hit {
                    continue;
                }
            }
            text = text.replace(alias, &entry.term);
            applied.push(MemoryReplacement {
                from: alias.to_string(),
                to: entry.term.clone(),
                kind: if is_contextual {
                    ReplacementKind::AliasContextual
                } else {
                    ReplacementKind::AliasDirect
                },
            });
        }

        (text, applied)
    }

    pub fn default_demo_memory() -> Self {
        Self::parse_markdown(
            r#"# DoraVoice Personal Memory (memory.md)

## Hotwords
- Qwen | pinyin: kwen,qianwen | aliases: 千问,千万 | require_ctx: 模型,ai,本地,asr,部署,token,0.6b,1.7b,3.1,27b,语音,百炼,mlx,开源 | abstain_if: 别买,不要,收入,赚,几千万,网红,注意,一定,亿,块,元
- 小晚 | pinyin: xiaowan | aliases: 小碗,小婉 | require_ctx: 老师,不在,群,视频,说,做,推,关注,谢谢 | abstain_if: 端,拿,盛,米线,饭,汤,吃,菜,洗
- DoraVoice | pinyin: duolavoice | aliases: 多拉声音,朵拉语音,多拉语音
- Antigravity | aliases: 反重力

## Exact Rules
- 千万asr => Qwen-ASR
- 哈基米一 => 哈基米一号远征队
"#,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast2s_converts_broad_traditional_chinese_chars_and_phrases() {
        assert_eq!(
            to_simplified_zh("廣東臺灣藝術企劃怎麼千問語音識別"),
            "广东台湾艺术企划怎么千问语音识别"
        );
    }

    #[test]
    fn extract_correction_suggestion_finds_clean_edits_and_rejects_noise() {
        assert_eq!(
            extract_correction_suggestion("怎么才能知道用了本地的千问呢？", "怎么才能知道用了本地的Qwen呢？"),
            Some(("千问".to_string(), "Qwen".to_string()))
        );
        assert_eq!(
            extract_correction_suggestion("谢谢小碗老师", "谢谢小晚老师"),
            Some(("碗".to_string(), "晚".to_string()))
        );
        assert_eq!(
            extract_correction_suggestion(
                "本地的千问模型",
                "前面有一段无关长文内容本地的Qwen模型后面还有一段无关长文内容"
            ),
            Some(("千问".to_string(), "Qwen".to_string()))
        );
        // Secret-like edits must never become suggestions
        assert_eq!(
            extract_correction_suggestion("我的密钥", "我的密钥sk-abc1234567890"),
            None
        );
        // Identical text ignored
        assert_eq!(extract_correction_suggestion("你好", "你好"), None);
    }
}
