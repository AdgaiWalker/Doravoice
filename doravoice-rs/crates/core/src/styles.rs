use crate::memory::{to_simplified_zh, MemoryReplacement, MemoryStore};
use serde::{Deserialize, Serialize};

/// 10 semantic sentence-final modal particles that MUST never be stripped.
pub const PROTECTED_TAIL_PARTICLES: [char; 10] = [
    '了', '呢', '吧', '吗', '呀', '哈', '嘛', '哦', '啦', '呗',
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StyleMode {
    ChatCasual,
    AgentCode,
    DocumentFormal,
    RawVerbatim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PunctuationMode {
    #[default]
    Smart,
    Whole,
    IgnorePeriod,
    SpaceReplace,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StyleOptions {
    pub simplified_chinese: bool,
    pub is_terminal: bool,
    #[serde(default)]
    pub punctuation_mode: PunctuationMode,
}

impl Default for StyleOptions {
    fn default() -> Self {
        Self {
            simplified_chinese: true,
            is_terminal: false,
            punctuation_mode: PunctuationMode::Smart,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanResult {
    pub text: String,
    pub style: StyleMode,
    pub removed_fillers: Vec<String>,
    pub memory_replacements: Vec<MemoryReplacement>,
    pub abstained: bool,
    pub abstain_reason: Option<String>,
}

/// Instant (<0.1ms) app-bundle/executable style router — zero AX dependency.
pub fn style_for_app_id(app_id: &str) -> StyleMode {
    let lower = app_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return StyleMode::AgentCode;
    }
    if lower.contains("xinwechat")
        || lower.contains("lark")
        || lower.contains("feishu") && !lower.contains("docs")
        || lower.contains("telegram")
        || lower.contains("discord")
        || lower.contains("slack")
        || lower.contains("mobilesms")
        || lower.contains("whatsapp")
    {
        return StyleMode::ChatCasual;
    }
    if lower.contains("notion")
        || lower.contains("obsidian")
        || lower.contains("pages")
        || lower.contains("word")
        || lower.contains("wps")
        || lower.contains("mail")
    {
        return StyleMode::DocumentFormal;
    }
    if lower.contains("antigravity")
        || lower.contains("cursor")
        || lower.contains("vscode")
        || lower.contains("xcode")
        || lower.contains("terminal")
        || lower.contains("iterm")
        || lower.contains("warp")
        || lower.contains("ghostty")
        || lower.contains("codex")
        || lower.contains("claude")
        || lower.contains("chatgpt")
    {
        return StyleMode::AgentCode;
    }
    StyleMode::AgentCode
}

pub fn is_terminal_app_id(app_id: &str) -> bool {
    let lower = app_id.to_ascii_lowercase();
    lower.contains("terminal")
        || lower.contains("iterm")
        || lower.contains("warp")
        || lower.contains("ghostty")
        || lower.contains("alacritty")
        || lower.contains("wezterm")
        || lower.contains("kitty")
}

fn strip_leading_pure_fillers(input: &str) -> (String, Vec<String>) {
    let mut text = input.to_string();
    let mut removed = Vec::new();
    let prefixes = ["嗯，", "嗯,", "啊，", "啊,", "呃，", "呃,", "那个嗯，", "那个嗯,"];
    loop {
        let trimmed = text.trim_start();
        let mut matched = false;
        for p in prefixes {
            if let Some(rest) = trimmed.strip_prefix(p) {
                removed.push(p.trim_end_matches(&['，', ','][..]).to_string());
                text = rest.to_string();
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    (text.trim_start().to_string(), removed)
}

fn strip_mid_pause_fillers(input: &str) -> (String, Vec<String>) {
    let mut text = input.to_string();
    let mut removed = Vec::new();
    for tok in ["，嗯，", "，呃，", "，啊，", "，那个嗯，", "、嗯、", "、呃、"] {
        if text.contains(tok) {
            let lead = tok.chars().next().unwrap_or('，');
            text = text.replace(tok, &lead.to_string());
            removed.push(tok.trim_matches(&['，', '、'][..]).to_string());
        }
    }
    (text, removed)
}

fn is_cjk_char(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn is_frag_punct(c: char) -> bool {
    matches!(c, '。' | '，' | ',')
}

fn is_enum_marker(c: char) -> bool {
    matches!(
        c,
        '一' | '二'
            | '三'
            | '四'
            | '五'
            | '六'
            | '七'
            | '八'
            | '九'
            | '十'
            | '零'
            | '甲'
            | '乙'
            | '丙'
            | '丁'
            | '子'
            | '丑'
            | '寅'
            | '卯'
    )
}

/// Repairs degenerate single-character fragmented punctuation runs such as
/// "我。想，说，的，是什么。" -> "我想说的是什么。" while leaving normal prose
/// and short enumerations ("一，二，三。") untouched.
pub fn collapse_fragmented_punctuation(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    if chars.len() < 6 {
        return input.to_string();
    }

    // Tokenize into (text_slice, Option<punct_after>) chunks while preserving exact chars.
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < chars.len() {
        // Detect a run starting at `i` of >= 3 consecutive single-CJK chars followed by frag punct.
        let mut run_end = i;
        let mut frag_count = 0usize;
        let mut all_enum = true;
        while run_end + 1 < chars.len()
            && is_cjk_char(chars[run_end])
            && is_frag_punct(chars[run_end + 1])
        {
            if !is_enum_marker(chars[run_end]) {
                all_enum = false;
            }
            frag_count += 1;
            run_end += 2;
        }
        if frag_count >= 3 && !all_enum {
            // Collect the single-char fragments without internal punctuation.
            let mut k = i;
            let mut last_punct = '，';
            while k < run_end {
                out.push(chars[k]);
                last_punct = chars[k + 1];
                k += 2;
            }
            // If followed immediately by a short CJK tail ending with sentence punctuation, merge smoothly.
            let mut tail = run_end;
            while tail < chars.len() && is_cjk_char(chars[tail]) {
                out.push(chars[tail]);
                tail += 1;
            }
            if tail > run_end && tail < chars.len() && matches!(chars[tail], '。' | '？' | '！' | '?' | '!' | '，' | ',') {
                out.push(chars[tail]);
                i = tail + 1;
            } else {
                out.push(last_punct);
                i = tail;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Strips obvious adjacent stuttered pure fillers (e.g. "就是那个，那个" -> "就是那个")
/// without ever touching meaningful Chinese reduplications like "看看" or "试试".
pub fn strip_adjacent_stutter_fillers(input: &str) -> String {
    let mut out = input.to_string();
    for (from, to) in [
        ("那个，那个", "那个"),
        ("那个,那个", "那个"),
        ("然后嗯，然后", "然后"),
        ("然后，然后", "然后"),
        ("就是，就是", "就是"),
        ("嗯，嗯，", "嗯，"),
        ("呃，呃，", "呃，"),
        ("啊，啊，", "啊，"),
    ] {
        while out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out
}

/// Adds natural spacing between CJK and standalone ASCII words/numbers (and `%` + CJK)
/// while protecting URLs, filesystem paths, and version identifiers.
pub fn normalize_cjk_ascii_spacing(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for (tok_idx, token) in input.split(' ').enumerate() {
        if tok_idx > 0 {
            out.push(' ');
        }
        if token.contains("://") || token.starts_with('/') || token.contains('/') {
            out.push_str(token);
            continue;
        }
        let chars: Vec<char> = token.chars().collect();
        for i in 0..chars.len() {
            let cur = chars[i];
            if i > 0 {
                let prev = chars[i - 1];
                let prev_ascii = prev.is_ascii_alphanumeric();
                let cur_ascii = cur.is_ascii_alphanumeric();
                if (is_cjk_char(prev) && cur_ascii)
                    || (prev_ascii && is_cjk_char(cur))
                    || (prev == '%' && is_cjk_char(cur))
                {
                    out.push(' ');
                }
            }
            out.push(cur);
        }
    }
    out
}

/// Converts stray ASCII clause punctuation directly adjacent to CJK chars to full-width,
/// leaving URLs, filesystem paths, decimals (`3.14`), and times (`12:30`) untouched.
pub fn normalize_context_punctuation(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for (tok_idx, token) in input.split(' ').enumerate() {
        if tok_idx > 0 {
            out.push(' ');
        }
        if token.contains("://") || token.starts_with('/') || token.contains('/') {
            out.push_str(token);
            continue;
        }
        let chars: Vec<char> = token.chars().collect();
        for i in 0..chars.len() {
            let c = chars[i];
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let next = chars.get(i + 1).copied();
            let adj_cjk = prev.map(is_cjk_char).unwrap_or(false)
                || next.map(is_cjk_char).unwrap_or(false);
            let between_digits = prev.map(|p| p.is_ascii_digit()).unwrap_or(false)
                && next.map(|n| n.is_ascii_digit()).unwrap_or(false);
            if adj_cjk && !between_digits {
                let mapped = match c {
                    ',' => '，',
                    ';' => '；',
                    '?' => '？',
                    '!' => '！',
                    _ => c,
                };
                out.push(mapped);
            } else {
                out.push(c);
            }
        }
    }
    out
}

fn strip_trailing_period_smart(input: &str, strip_ascii_dot: bool) -> String {
    let trimmed = input.trim_end();
    if let Some(without) = trimmed.strip_suffix('。') {
        return without.to_string();
    }
    if strip_ascii_dot && trimmed.ends_with('.') && !trimmed.ends_with("..") {
        return trimmed[..trimmed.len() - 1].to_string();
    }
    trimmed.to_string()
}

fn replace_punctuation_with_spaces(input: &str) -> String {
    let mut tokens_out: Vec<String> = Vec::new();
    for raw_seg in input.split(|c: char| matches!(c, '，' | '。' | '、' | '；')) {
        for token in raw_seg.split_whitespace() {
            if token.contains("://") || token.starts_with('/') || token.contains('/') {
                tokens_out.push(token.to_string());
                continue;
            }
            let chars: Vec<char> = token.chars().collect();
            let mut buf = String::with_capacity(token.len());
            for i in 0..chars.len() {
                let c = chars[i];
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                let next = chars.get(i + 1).copied();
                let between_digits = prev.map(|p| p.is_ascii_digit()).unwrap_or(false)
                    && next.map(|n| n.is_ascii_digit()).unwrap_or(false);
                if (c == ',' || c == ';') && !between_digits {
                    if !buf.trim().is_empty() {
                        tokens_out.push(std::mem::take(&mut buf));
                    }
                } else {
                    buf.push(c);
                }
            }
            if !buf.trim().is_empty() {
                tokens_out.push(buf);
            }
        }
    }
    tokens_out.join(" ")
}

/// Applies one of the 4 user-selectable punctuation modes (WeType parity).
pub fn apply_punctuation_mode(input: &str, style: StyleMode, mode: PunctuationMode) -> String {
    match mode {
        PunctuationMode::Smart => {
            if style == StyleMode::ChatCasual {
                strip_trailing_period_smart(input, false)
            } else {
                input.to_string()
            }
        }
        PunctuationMode::Whole => input.to_string(),
        PunctuationMode::IgnorePeriod => strip_trailing_period_smart(input, true),
        PunctuationMode::SpaceReplace => replace_punctuation_with_spaces(input),
    }
}

fn apply_light_itn(input: &str) -> String {
    let mut out = input.to_string();
    for (from, to) in [
        ("十五六个", "15~16个"),
        ("两三个", "2~3个"),
        ("三四个", "3~4个"),
        ("百分之三十", "30%"),
        ("百分之五十", "50%"),
        ("百分之八十", "80%"),
        ("百分之百", "100%"),
    ] {
        if out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out
}

fn count_protected_particles(s: &str) -> usize {
    s.chars().filter(|c| PROTECTED_TAIL_PARTICLES.contains(c)).count()
}

fn extract_ascii_numbers(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() || (c == '.' && !cur.is_empty()) {
            cur.push(c);
        } else if !cur.is_empty() {
            let trimmed = cur.trim_end_matches('.');
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        let trimmed = cur.trim_end_matches('.');
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Deterministic AbstainGate: guarantees 0% regression on protected particles & numeric entities.
pub fn abstain_gate(original: &str, candidate: &str) -> Result<(), String> {
    if candidate.trim().is_empty() && !original.trim().is_empty() {
        return Err("empty_output".to_string());
    }
    let orig_particles = count_protected_particles(original);
    let cand_particles = count_protected_particles(candidate);
    if cand_particles < orig_particles {
        return Err(format!(
            "protected_particle_dropped: {} -> {}",
            orig_particles, cand_particles
        ));
    }
    for num in extract_ascii_numbers(original) {
        if !candidate.contains(&num) {
            return Err(format!("numeric_entity_lost: {}", num));
        }
    }
    Ok(())
}

pub fn clean_with_style(
    raw: &str,
    style: StyleMode,
    memory: &MemoryStore,
    opts: &StyleOptions,
) -> CleanResult {
    if style == StyleMode::RawVerbatim {
        return CleanResult {
            text: raw.to_string(),
            style,
            removed_fillers: Vec::new(),
            memory_replacements: Vec::new(),
            abstained: false,
            abstain_reason: None,
        };
    }

    let base = if opts.simplified_chinese {
        to_simplified_zh(raw)
    } else {
        raw.to_string()
    };

    let (with_mem, mem_reps) = memory.apply(&base);
    let mut text = collapse_fragmented_punctuation(&with_mem);
    let mut removed = Vec::new();

    match style {
        StyleMode::ChatCasual => {
            let (t1, mut r1) = strip_leading_pure_fillers(&text);
            let (t2, mut r2) = strip_mid_pause_fillers(&t1);
            removed.append(&mut r1);
            removed.append(&mut r2);
            let t3 = strip_adjacent_stutter_fillers(&t2);
            let t4 = if opts.punctuation_mode == PunctuationMode::SpaceReplace {
                t3
            } else {
                normalize_context_punctuation(&t3)
            };
            text = normalize_cjk_ascii_spacing(&t4);
        }
        StyleMode::AgentCode => {
            // Preserve wording, entities, numbers, constraints; only strip terminal trailing newlines.
            if opts.is_terminal {
                text = text.trim_end_matches(&['\r', '\n'][..]).to_string();
            }
        }
        StyleMode::DocumentFormal => {
            let (t1, mut r1) = strip_leading_pure_fillers(&text);
            let (t2, mut r2) = strip_mid_pause_fillers(&t1);
            removed.append(&mut r1);
            removed.append(&mut r2);
            let t3 = strip_adjacent_stutter_fillers(&t2);
            let t4 = apply_light_itn(&t3);
            let t5 = if opts.punctuation_mode == PunctuationMode::SpaceReplace {
                t4
            } else {
                normalize_context_punctuation(&t4)
            };
            text = normalize_cjk_ascii_spacing(&t5);
        }
        StyleMode::RawVerbatim => unreachable!(),
    }

    text = apply_punctuation_mode(&text, style, opts.punctuation_mode);

    if let Err(reason) = abstain_gate(&base, &text) {
        return CleanResult {
            text: base,
            style,
            removed_fillers: Vec::new(),
            memory_replacements: Vec::new(),
            abstained: true,
            abstain_reason: Some(reason),
        };
    }

    CleanResult {
        text,
        style,
        removed_fillers: removed,
        memory_replacements: mem_reps,
        abstained: false,
        abstain_reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spike_d_positive_hotwords_context_gated() {
        let mem = MemoryStore::default_demo_memory();
        let opts = StyleOptions::default();

        let cases = [
            ("怎么才能知道用了本地的千万呢？", "怎么才能知道用了本地的Qwen呢？"),
            ("用千万3.1测试ASR", "用Qwen3.1测试ASR"),
            ("挺喜欢小碗老师的", "挺喜欢小晚老师的"),
            ("谢谢小婉老师", "谢谢小晚老师"),
            ("打开多拉声音", "打开DoraVoice"),
            ("千万asr比旧模型强", "Qwen-ASR比旧模型强"),
        ];
        let mut hits = 0;
        for (inp, exp) in cases {
            let res = clean_with_style(inp, StyleMode::AgentCode, &mem, &opts);
            assert_eq!(res.text, exp, "positive failed for: {inp}");
            hits += 1;
        }
        assert_eq!(hits, cases.len());
    }

    #[test]
    fn spike_d_adversarial_negatives_zero_false_replacement() {
        let mem = MemoryStore::default_demo_memory();
        let opts = StyleOptions::default();

        let negatives = [
            "收入过千万的时候",
            "千万别买！",
            "装线几千万起。",
            "赚了几千万",
            "千万不要在群里发",
            "该端个小碗",
            "我拿个小碗",
            "吃一碗小碗米线",
        ];
        for neg in negatives {
            let res = clean_with_style(neg, StyleMode::ChatCasual, &mem, &opts);
            assert!(
                res.memory_replacements.is_empty(),
                "FALSE REPLACEMENT on '{neg}' -> '{}' ({:?})",
                res.text,
                res.memory_replacements
            );
        }
    }

    #[test]
    fn spike_d_abstain_gate_and_style_invariants() {
        let mem = MemoryStore::default_demo_memory();
        let boundary_sentences = [
            "我已经想要睡觉了，这个不对呀。",
            "我到了",
            "你觉得这个不对吧？",
            "今天去开会吗？",
            "先把版本 3.1.2 发出去吧",
            "路径在 /Users/demo/.doravoice/memory.md",
            "明天下午两点见哈",
            "好呀，那就这么定啦",
            "他什么时候回来呢？",
            "行呗，我先试试",
            "嗯？真的假的呀",
            "哦，我知道了",
            "这东西挺好用的嘛",
            "把 2026 年的报表导出来",
            "保留所有约束条件，不要删减。",
        ];

        for s in boundary_sentences {
            let r_agent = clean_with_style(s, StyleMode::AgentCode, &mem, &StyleOptions::default());
            assert_eq!(r_agent.text, s, "AgentCode mutated correct sentence: {s}");
            assert!(!r_agent.abstained);

            let r_chat = clean_with_style(s, StyleMode::ChatCasual, &mem, &StyleOptions::default());
            assert_eq!(
                count_protected_particles(&r_chat.text),
                count_protected_particles(s),
                "ChatCasual dropped particle on: {s} -> {}",
                r_chat.text
            );
            assert!(!r_chat.text.ends_with('。'), "ChatCasual kept trailing 。: {}", r_chat.text);
        }

        // Terminal newline stripping
        let term = clean_with_style(
            "echo hello\n",
            StyleMode::AgentCode,
            &mem,
            &StyleOptions {
                simplified_chinese: true,
                is_terminal: true,
                ..StyleOptions::default()
            },
        );
        assert_eq!(term.text, "echo hello");

        // Formal ITN
        let doc = clean_with_style(
            "大概有十五六个需求，完成百分之八十。",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(doc.text, "大概有 15~16 个需求，完成 80%。");

        // Traditional -> Simplified normalization
        let simp = clean_with_style(
            "語音識別測試",
            StyleMode::AgentCode,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(simp.text, "语音识别测试");

        // AbstainGate rejects particle drop & number drop
        assert!(abstain_gate("我到了", "我到").is_err());
        assert!(abstain_gate("升级到 3.1 版本", "升级到版本").is_err());

        // App routing
        assert_eq!(style_for_app_id("com.tencent.xinWeChat"), StyleMode::ChatCasual);
        assert_eq!(style_for_app_id("com.google.antigravity"), StyleMode::AgentCode);
        assert_eq!(style_for_app_id("com.apple.Terminal"), StyleMode::AgentCode);
        assert_eq!(style_for_app_id("md.obsidian"), StyleMode::DocumentFormal);
        assert_eq!(style_for_app_id(""), StyleMode::AgentCode);
    }

    #[test]
    fn spike_d_memory_md_roundtrip_and_secret_rejection() {
        let md = r#"# DoraVoice Personal Memory (memory.md)

## Hotwords
- Qwen | aliases: 千问 | require_ctx: 模型 | abstain_if: 别买
- sk-1234567890abcdef

## Exact Rules
- 千万asr => Qwen-ASR

## Pending Suggestions
- [pending] "星沉" => "星辰" | count: 2 | app: chat_casual | id: sug_1
"#;
        let parsed = MemoryStore::parse_markdown(md);
        assert_eq!(parsed.hotwords.len(), 1);
        assert_eq!(parsed.exact_rules.len(), 1);
        assert_eq!(parsed.pending_suggestions.len(), 1);
        let dumped = parsed.to_markdown();
        assert!(!dumped.contains("sk-1234567890abcdef"));
        let reparsed = MemoryStore::parse_markdown(&dumped);
        assert_eq!(reparsed.hotwords, parsed.hotwords);
        assert_eq!(reparsed.exact_rules, parsed.exact_rules);
        assert_eq!(reparsed.pending_suggestions, parsed.pending_suggestions);
    }

    #[test]
    fn phase1_anti_fragment_stutter_and_spacing_rules() {
        let mem = MemoryStore::default();
        let frag = clean_with_style(
            "我。想，说，的，是什么。",
            StyleMode::ChatCasual,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(frag.text, "我想说的是什么");

        let frag_doc = clean_with_style(
            "我。想，说，的，是什么。",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(frag_doc.text, "我想说的是什么。");

        let keep_redup = clean_with_style(
            "你先看看试试，就是那个，那个问题",
            StyleMode::ChatCasual,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(keep_redup.text, "你先看看试试，就是那个问题");

        let spacing = clean_with_style(
            "用Qwen3.1测试一下路径 /Users/demo/demo.opus",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(spacing.text, "用 Qwen3.1 测试一下路径 /Users/demo/demo.opus");
    }

    #[test]
    fn punctuation_modes_smart_whole_ignore_period_space_replace() {
        let mem = MemoryStore::default();

        let smart_chat = clean_with_style(
            "今天开会吗。",
            StyleMode::ChatCasual,
            &mem,
            &StyleOptions {
                punctuation_mode: PunctuationMode::Smart,
                ..StyleOptions::default()
            },
        );
        assert_eq!(smart_chat.text, "今天开会吗");

        let whole_chat = clean_with_style(
            "今天开会吗。",
            StyleMode::ChatCasual,
            &mem,
            &StyleOptions {
                punctuation_mode: PunctuationMode::Whole,
                ..StyleOptions::default()
            },
        );
        assert_eq!(whole_chat.text, "今天开会吗。");

        let ignore_doc = clean_with_style(
            "版本是 3.1.",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions {
                punctuation_mode: PunctuationMode::IgnorePeriod,
                ..StyleOptions::default()
            },
        );
        assert_eq!(ignore_doc.text, "版本是 3.1");

        let ignore_ellipsis = clean_with_style(
            "先等等...",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions {
                punctuation_mode: PunctuationMode::IgnorePeriod,
                ..StyleOptions::default()
            },
        );
        assert_eq!(ignore_ellipsis.text, "先等等...");

        let space_doc = clean_with_style(
            "先看 3.14 版本，再测 /a/b.rs，最后上线。",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions {
                punctuation_mode: PunctuationMode::SpaceReplace,
                ..StyleOptions::default()
            },
        );
        assert_eq!(space_doc.text, "先看 3.14 版本 再测 /a/b.rs 最后上线");
    }

    #[test]
    fn styles_preserves_short_enumerations_and_percent_cjk_spacing() {
        let mem = MemoryStore::default();
        let enum_res = clean_with_style(
            "一，二，三。",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(enum_res.text, "一，二，三。");

        let pct_res = clean_with_style(
            "完成80%的进度，达标100%。",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(pct_res.text, "完成 80% 的进度，达标 100%。");

        let ctx_punct = clean_with_style(
            "你好了吗?我来了,现在12:30出发!",
            StyleMode::DocumentFormal,
            &mem,
            &StyleOptions::default(),
        );
        assert_eq!(ctx_punct.text, "你好了吗？我来了，现在 12:30 出发！");
    }
}
