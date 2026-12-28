//! Translation by networks that run on this computer's graphics card.
//!
//! Two networks of the same kind can be installed: one for every pair of languages,
//! and one trained further on Japanese comics, which is better at those.
mod graph;
mod pack;
mod run;
mod tokens;
mod weights;

use crate::language::Language;
use run::{Decoder, Job};
use std::{collections::HashMap, path::PathBuf};
use sumiya_core::{Ctl, Error, ErrorKind, Provider, Result};
use sumiya_inference::Engine;
use tokio::sync::OnceCell;

/// Marks of the conversation the networks were trained on.
const START: &str = "<｜hy_begin▁of▁sentence｜>";
const ASK: &str = "<｜hy_User｜>";
const ANSWER: &str = "<｜hy_Assistant｜>";
const STOP: [&str; 3] = [
    "<｜hy_place▁holder▁no▁2｜>",
    "<｜hy_end▁of▁sentence｜>",
    "<｜hy_EOT｜>",
];
/// Tokens of the page shown for context, and lines translated together. The rest of
/// the memory is for the answers.
const CONTEXT: usize = 260;
const TOGETHER: usize = 24;
/// Graphics memory of an open network, and the smallest card it makes sense on.
const NEEDED: u64 = 3800 << 20;
const SMALLEST: u64 = 5 << 30;
/// About 1.6 GiB on the card, plus the active part of the weights while opening.
const SHARED: u64 = 2 << 30;
/// Cards with less memory than this hold one translation network at a time.
const ROOMY: u64 = 10 << 30;
/// Longest text of a single balloon, in tokens.
const LONGEST: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    General,
    /// Trained on Japanese comics.
    Manga,
}
impl Voice {
    /// Its name among the components.
    const fn part(self) -> &'static str {
        match self {
            Self::General => "translation",
            Self::Manga => "translation-manga",
        }
    }
    /// Part of the key of saved translations.
    pub const fn name(self) -> &'static str {
        match self {
            Self::General => "hy-mt3-1.8b-2",
            Self::Manga => "hy-mt2-1.8b-manga3-3",
        }
    }
}

pub struct Translator {
    engine: Engine,
    folders: [Option<PathBuf>; 2],
    networks: [OnceCell<Decoder>; 2],
}

impl Translator {
    pub fn new(engine: Engine, general: Option<PathBuf>, manga: Option<PathBuf>) -> Self {
        Self {
            engine,
            folders: [general, manga],
            networks: [const { OnceCell::const_new() }; 2],
        }
    }
    /// The network for a pair of languages, or why there is none.
    pub fn voice(&self, from: Language, to: Language) -> Result<Voice> {
        if from == to {
            return Err(
                Error::new(ErrorKind::Unsupported, format!("{from} into itself"))
                    .key("translate-unavailable"),
            );
        }
        let [general, manga] = &self.folders;
        if from == Language::Japanese && manga.is_some() {
            return Ok(Voice::Manga);
        }
        if general.is_some() {
            return Ok(Voice::General);
        }
        Err(if manga.is_some() {
            Error::new(
                ErrorKind::Unsupported,
                format!("{from} to {to} needs the general network"),
            )
            .key("translate-unavailable")
        } else {
            Error::new(ErrorKind::Component, "no translation network is installed")
                .key("error-translation-component")
        })
    }
    /// Names the networks that would work on a pair, for keeping what they wrote.
    pub fn name(&self, from: Language, to: Language) -> Result<String> {
        let voice = self.voice(from, to)?;
        let second = (voice == Voice::Manga && to != Language::English).then(|| self.second());
        Ok(second.map_or(voice.name().to_owned(), |s| {
            format!("{}+{}", voice.name(), s.name())
        }))
    }
    /// The network that goes on from English. The general one writes better Italian,
    /// where the card holds both.
    fn second(&self) -> Voice {
        let both = !cfg!(target_os = "android")
            && self.folders[Voice::General as usize].is_some()
            && self.engine.gpu().vram_total >= ROOMY;
        if both { Voice::General } else { Voice::Manga }
    }
    async fn network(&self, voice: Voice, ctl: &Ctl) -> Result<&Decoder> {
        let which = voice as usize;
        self.networks[which]
            .get_or_try_init(|| async {
                let folder = self.folders[which].as_ref().ok_or_else(|| {
                    Error::new(ErrorKind::Component, "the network is not installed")
                })?;
                self.engine.check_temperature()?;
                let usable = self.engine.available()?;
                let card = self.engine.gpu();
                if !card.halves {
                    return Err(Error::new(
                        ErrorKind::Unsupported,
                        "external half-precision weights",
                    )
                    .key("error-gpu-precision"));
                }
                if !cfg!(target_os = "android") && card.vram_total < SMALLEST {
                    return Err(Error::new(
                        ErrorKind::Unsupported,
                        format!("{} MiB of graphics memory", card.vram_total >> 20),
                    )
                    .key("error-translation-memory"));
                }
                // What does not fit would be moved to ordinary memory without a word, and
                // everything would crawl.
                if card.vram_free < NEEDED {
                    self.engine.release(ctl).await?;
                }
                // The packed weights alone occupy 1.3 GiB. On Android the GPU shares
                // memory with the reader, the system and every other application.
                if cfg!(target_os = "android") && self.engine.gpu().vram_free < SHARED {
                    return Err(Error::new(
                        ErrorKind::Gpu,
                        "not enough shared memory for translation",
                    )
                    .key("error-translation-memory"));
                }
                let mut last = None;
                // TensorRT-RTX does not know matrices in four bits.
                for provider in [Provider::Directml, Provider::Webgpu, Provider::Cuda] {
                    if !usable.contains(&provider) {
                        continue;
                    }
                    match Decoder::open(&self.engine, folder, voice.part(), provider, &STOP, ctl)
                        .await
                    {
                        Ok(network) => return Ok(network),
                        Err(e) if e.is_cancelled() => return Err(e),
                        Err(e) => {
                            tracing::warn!(%provider, "translation: {e:#}");
                            last = Some(e);
                        }
                    }
                }
                Err(last.unwrap_or_else(|| {
                    Error::new(
                        ErrorKind::Component,
                        "translation needs DirectML, WebGPU or CUDA",
                    )
                    .key("error-translation-provider")
                }))
            })
            .await
    }

    /// Translate the lines of a page, given in reading order. Every line sees the others.
    pub async fn translate(
        &self,
        lines: &[String],
        from: Language,
        to: Language,
        ctl: &Ctl,
    ) -> Result<Vec<String>> {
        self.translate_some(lines, None, from, to, ctl).await
    }
    /// Keep the entire dialogue as context even when only one answer is missing.
    pub async fn translate_some(
        &self,
        lines: &[String],
        jobs: Option<&[bool]>,
        from: Language,
        to: Language,
        ctl: &Ctl,
    ) -> Result<Vec<String>> {
        ctl.check()?;
        let voice = self.voice(from, to)?;
        if voice == Voice::Manga && to != Language::English {
            // Its Japanese was learnt against English. Going through it loses less than
            // the direct way: tenses and who speaks survive more often.
            let mut english = self
                .pair(voice, lines, jobs, from, Language::English, ctl)
                .await?;
            if let Some(jobs) = jobs {
                for (i, &needed) in jobs.iter().enumerate() {
                    if !needed {
                        english[i].clone_from(&lines[i]);
                    }
                }
            }
            return self
                .pair(self.second(), &english, jobs, Language::English, to, ctl)
                .await;
        }
        if matches!(from, Language::English | Language::Italian) {
            let calm: Vec<String> = lines.iter().map(|l| calm(l)).collect();
            return self.pair(voice, &calm, jobs, from, to, ctl).await;
        }
        self.pair(voice, lines, jobs, from, to, ctl).await
    }
    async fn pair(
        &self,
        voice: Voice,
        lines: &[String],
        jobs: Option<&[bool]>,
        from: Language,
        to: Language,
        ctl: &Ctl,
    ) -> Result<Vec<String>> {
        ctl.check()?;
        let mut out = answers(lines, jobs, to);
        if out.iter().all(Option::is_some) {
            return Ok(out.into_iter().flatten().collect());
        }
        let network = self.network(voice, ctl).await?;
        let tokens = network.tokens();
        let answer = tokens.mark(ANSWER)?;
        // A prefix is enough to tell whether this line fits the shared context.
        let mut prompts = (0..lines.len())
            .map(|i| tokens.prefix(&lines[i], CONTEXT))
            .peekable();
        let mut from_line = 0;
        while from_line < lines.len() {
            ctl.check()?;
            // As many lines as fit the context, at least one.
            let mut end = from_line;
            let mut size = 0;
            let mut jobs = Vec::new();
            while end - from_line < TOGETHER
                && let Some(mut prompt) =
                    prompts.next_if(|p| end == from_line || size + p.len() < CONTEXT)
            {
                ctl.check()?;
                size += prompt.len() + 1;
                if out[end].is_none() && prompt.len() <= LONGEST {
                    let limit = (prompt.len() * 3 + 16).clamp(24, LONGEST);
                    prompt.push(answer);
                    jobs.push(Job {
                        line: end,
                        prompt,
                        limit,
                    });
                }
                end += 1;
            }
            let group = &lines[from_line..end];
            let context = (group.len() > 1 && size <= CONTEXT).then_some(group);
            let mut halves: HashMap<usize, String> = HashMap::new();
            for (i, text) in self
                .round(network, voice, context, &jobs, from, to, ctl)
                .await?
            {
                let Some(text) = text else { continue };
                if text.is_empty() || context.is_some() && is_astray(&lines[i], &text) {
                    continue;
                }
                if context.is_some() && left_over(&lines[i], &text, from, to) > 0 {
                    halves.insert(i, text);
                } else {
                    out[i] = Some(text);
                }
            }
            // Now and then the page itself comes back instead of the line, or a word
            // stays as it was. Alone, the line leaves nothing else to translate.
            jobs.retain(|job| out[job.line].is_none());
            for job in &mut jobs {
                job.limit = LONGEST;
            }
            for (i, text) in self
                .round(network, voice, None, &jobs, from, to, ctl)
                .await?
            {
                let rest = |t: &str| left_over(&lines[i], t, from, to);
                out[i] = match (halves.remove(&i), text) {
                    (Some(first), Some(t)) if !t.is_empty() && rest(&t) < rest(&first) => Some(t),
                    (Some(first), _) => Some(first),
                    (None, text) => text,
                };
            }
            // Either the prompt or the answer was too long. Never save a prefix
            // as the translation of the whole balloon.
            for i in from_line..end {
                if out[i].is_none() {
                    out[i] = Some(
                        in_parts(&lines[i], to, |part| async move {
                            ctl.check()?;
                            if let Some(marks) = marks_only(part, to) {
                                return Ok(Some(marks));
                            }
                            let mut prompt = tokens.prefix(part, LONGEST + 1);
                            if prompt.len() > LONGEST {
                                return Ok(None);
                            }
                            prompt.push(answer);
                            let job = Job {
                                line: i,
                                prompt,
                                limit: LONGEST,
                            };
                            let mut result = self
                                .round(network, voice, None, &[job], from, to, ctl)
                                .await?;
                            Ok(result.pop().and_then(|(_, text)| text))
                        })
                        .await?,
                    );
                }
            }
            from_line = end;
        }
        Ok(out.into_iter().map(Option::unwrap_or_default).collect())
    }
    async fn round(
        &self,
        network: &Decoder,
        voice: Voice,
        context: Option<&[String]>,
        jobs: &[Job],
        from: Language,
        to: Language,
        ctl: &Ctl,
    ) -> Result<Vec<(usize, Option<String>)>> {
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        let tokens = network.tokens();
        let mut shared = vec![tokens.mark(START)?, tokens.mark(ASK)?];
        shared.extend(tokens.encode(&instructions(voice, context, from, to)));
        let mut out = Vec::with_capacity(jobs.len());
        network
            .write(&shared, jobs, ctl, |job, text| {
                out.push((jobs[job].line, text.map(|s| tidy(&s))))
            })
            .await?;
        Ok(out)
    }
}

/// Prefer the sentence break nearest the middle, then a word boundary. CJK text
/// without punctuation can still be divided between two complete characters.
fn split(text: &str) -> Option<(&str, &str)> {
    let middle = text.len() / 2;
    let at = text
        .char_indices()
        .skip(1)
        .min_by_key(|(i, c)| {
            let before = &text[..*i];
            let rank = if before.ends_with(['。', '！', '？', '.', '!', '?', '\n']) {
                0
            } else if c.is_whitespace() || before.ends_with(['、', '，', ',', ';', ':']) {
                1
            } else {
                2
            };
            (rank, i.abs_diff(middle))
        })?
        .0;
    let (a, b) = text.split_at(at);
    Some((a.trim_end(), b.trim_start()))
}

/// `None` asks for a shorter prompt. If the network cannot finish even that,
/// leave the original balloon visible rather than replacing just part of it.
async fn in_parts<'a, F>(
    text: &'a str,
    to: Language,
    mut translate: impl FnMut(&'a str) -> F + Send,
) -> Result<String>
where
    F: Future<Output = Result<Option<String>>> + Send,
{
    let mut stack = vec![text.trim()];
    let mut out = String::new();
    let mut splits = 0;
    while let Some(part) = stack.pop() {
        if splits > 0
            && let Some(answer) = translate(part).await?
        {
            if answer.trim().is_empty() {
                return Ok(String::new());
            }
            if !out.is_empty() && !to.is_dense() {
                out.push(' ');
            }
            out.push_str(answer.trim());
            continue;
        }
        // Bound retries even when every answer runs into the limit.
        let Some((a, b)) = split(part).filter(|_| splits < 64) else {
            return Ok(String::new());
        };
        splits += 1;
        stack.extend([b, a]);
    }
    Ok(out)
}

/// The wording each network was trained with. What follows is the text itself.
fn instructions(voice: Voice, context: Option<&[String]>, from: Language, to: Language) -> String {
    let page = context.map(|c| c.join("\n"));
    if voice == Voice::General && !matches!(from, Language::English | Language::Italian) {
        let to = chinese_name(to);
        return match page {
            Some(page) => format!(
                "【背景信息】\n漫画对白，同一页的台词如下：\n{page}\n\n请结合背景信息将以下文本翻译为{to}，只翻译【待翻译文本】，不要翻译背景信息。\n\n【待翻译文本】\n"
            ),
            None => format!("将以下文本翻译为{to}，注意只需要输出翻译后的结果，不要额外解释：\n\n"),
        };
    }
    let page = page
        .map(|p| format!("Context, the lines of the page:\n{p}\n\n"))
        .unwrap_or_default();
    let (from, to) = (english_name(from), english_name(to));
    format!(
        "{page}Translate the following text from {from} into {to} as natural, concise manga dialogue. Preserve specific nouns, exact meaning, speaker intent, tone, punctuation, and sound effects. Output only the translated result without any explanation:\n\n"
    )
}
const fn english_name(language: Language) -> &'static str {
    match language {
        Language::Japanese => "Japanese",
        Language::Chinese => "Simplified Chinese",
        Language::Traditional => "Traditional Chinese",
        Language::Korean => "Korean",
        Language::English => "English",
        Language::Italian => "Italian",
    }
}
const fn chinese_name(language: Language) -> &'static str {
    match language {
        Language::Japanese => "日语",
        Language::Chinese => "简体中文",
        Language::Traditional => "繁体中文",
        Language::Korean => "韩语",
        Language::English => "英语",
        Language::Italian => "意大利语",
    }
}

/// Only `None` needs a job; the other lines still participate in the prompt.
fn answers(lines: &[String], jobs: Option<&[bool]>, to: Language) -> Vec<Option<String>> {
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            if jobs.is_some_and(|j| !j[i]) {
                Some(String::new())
            } else {
                marks_only(line, to)
            }
        })
        .collect()
}

/// Exclamations need no network.
fn marks_only(text: &str, to: Language) -> Option<String> {
    if text.chars().any(char::is_alphanumeric) {
        return None;
    }
    if to.is_dense() {
        return Some(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '！' => out.push('!'),
            '？' => out.push('?'),
            '…' | '‥' => out.push_str("..."),
            '。' | '．' => out.push('.'),
            '、' | '，' => out.push(','),
            '～' | '〜' => out.push('~'),
            _ => out.push(c),
        }
    }
    Some(out)
}
/// Western comics are lettered in capitals, which the networks take for abbreviations
/// and names. Write them as ordinary sentences.
fn calm(text: &str) -> String {
    let upper = text.chars().filter(|c| c.is_uppercase()).count();
    let lower = text.chars().filter(|c| c.is_lowercase()).count();
    if upper < 3 || lower * 4 > upper {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut begins = true;
    let mut letters = text.chars().peekable();
    let mut previous = None;
    while let Some(c) = letters.next() {
        let next = letters.peek().copied();
        let apart = |letter: Option<char>| letter.is_none_or(|c| !c.is_alphanumeric());
        // The English "I" stands alone.
        let alone = c == 'I' && apart(previous) && apart(next);
        if begins || alone {
            out.push(c)
        } else {
            out.extend(c.to_lowercase())
        }
        if c.is_alphanumeric() {
            begins = false;
        } else if matches!(c, '!' | '?') || (c == '.' && previous != Some('.') && next != Some('.'))
        {
            begins = true;
        }
        previous = Some(c);
    }
    out
}
/// Words that were not translated, between languages that share their letters. Names
/// stay as they are and do not count.
fn left_over(line: &str, answer: &str, from: Language, to: Language) -> usize {
    let latin = |l| matches!(l, Language::English | Language::Italian);
    if !latin(from) || !latin(to) {
        return 0;
    }
    let words = |t: &str| -> Vec<String> {
        t.split(|c: char| !c.is_alphabetic())
            .filter(|w| w.chars().count() >= 3)
            .map(str::to_owned)
            .collect()
    };
    // The first word of a sentence has a capital whatever it is.
    let first = line.trim_start_matches(|c: char| !c.is_alphabetic());
    let known: Vec<String> = words(line)
        .into_iter()
        .filter(|w| first.starts_with(w.as_str()) || !w.starts_with(char::is_uppercase))
        .map(|w| w.to_lowercase())
        .collect();
    words(answer)
        .iter()
        .filter(|w| known.contains(&w.to_lowercase()))
        .count()
}
/// The answer is about more than the line.
fn is_astray(line: &str, answer: &str) -> bool {
    answer.is_empty()
        || answer.contains('\n')
        || answer.contains("【")
        || answer.chars().count() > line.chars().count() * 7 + 40
}
fn tidy(text: &str) -> String {
    let text = text.trim();
    let quoted = ['"', '“'].iter().any(|q| text.starts_with(*q))
        && ['"', '”'].iter().any(|q| text.ends_with(*q))
        && text
            .chars()
            .filter(|c| matches!(c, '"' | '“' | '”'))
            .count()
            == 2;
    if quoted {
        text.trim_matches(['"', '“', '”']).to_owned()
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn long_prompts_and_unfinished_answers_are_translated_in_order() {
        let text = "一。二。三。四。";
        let result = in_parts(text, Language::English, |part| async move {
            Ok(match part {
                "一。二。" => None,
                "一。" => Some("One.".into()),
                "二。" => Some("Two.".into()),
                "三。四。" => Some("Three. Four.".into()),
                _ => panic!("unexpected part: {part}"),
            })
        })
        .await
        .unwrap();
        assert_eq!(result, "One. Two. Three. Four.");
        let long = "平仮名".repeat(90);
        let back = in_parts(&long, Language::Japanese, |part| async move {
            Ok((part.len() < LONGEST).then(|| part.to_owned()))
        })
        .await
        .unwrap();
        assert_eq!(back, long);
        let missing = in_parts("A. B.", Language::Italian, |part| async move {
            Ok(Some(if part == "A." {
                "A.".to_owned()
            } else {
                String::new()
            }))
        })
        .await
        .unwrap();
        assert!(missing.is_empty());
    }
    #[test]
    fn marks_and_quotes() {
        assert_eq!(marks_only("！？", Language::Italian).as_deref(), Some("!?"));
        assert_eq!(
            marks_only("……", Language::English).as_deref(),
            Some("......")
        );
        assert_eq!(marks_only("♡", Language::English).as_deref(), Some("♡"));
        assert_eq!(
            marks_only("♡…?! ！", Language::English).as_deref(),
            Some("♡...?! !")
        );
        assert_eq!(marks_only("え？", Language::English), None);
        assert_eq!(
            calm("STAY BACK! I'M NOT DONE. WAIT, I SAID"),
            "Stay back! I'm not done. Wait, I said"
        );
        assert_eq!(calm("OK, let's go"), "OK, let's go");
        assert_eq!(calm("NOW... HERE?"), "Now... here?");
        assert_eq!(calm("NOW... HERE. RUN!"), "Now... here. Run!");
        assert_eq!(tidy(" \"Hey!\" "), "Hey!");
        assert_eq!(tidy("\"Hey\" and \"you\""), "\"Hey\" and \"you\"");
        assert!(is_astray("はい", "Yes\nNo") && !is_astray("はい", "Yes!"));
    }
    #[test]
    fn words_left_as_they_were() {
        let count = |line, answer| left_over(line, answer, Language::English, Language::Italian);
        assert_eq!(
            count(
                "No way... I thought it was you",
                "No way... Pensavo fossi tu"
            ),
            1
        );
        assert_eq!(
            count(
                "...Seriously, who am I like?",
                "...Seriously, a chi somiglio?"
            ),
            1
        );
        assert_eq!(count("Hey look, it's Pepper.", "Ehi, guarda, è Pepper."), 0);
        assert_eq!(
            left_over("違う", "違う", Language::Japanese, Language::Italian),
            0
        );
    }
    #[test]
    fn a_corrected_line_keeps_its_neighbours_in_the_prompt_but_not_in_the_jobs() {
        let page = ["before".into(), "corrected".into(), "after".into()];
        let out = answers(&page, Some(&[false, true, false]), Language::Italian);
        assert_eq!(out, [Some(String::new()), None, Some(String::new())]);
        let prompt = instructions(
            Voice::General,
            Some(&page),
            Language::English,
            Language::Italian,
        );
        assert!(prompt.contains("before\ncorrected\nafter"));
    }
    #[test]
    fn context_comes_first() {
        let page = ["一".to_owned(), "二".to_owned()];
        let text = instructions(
            Voice::Manga,
            Some(&page),
            Language::Japanese,
            Language::Italian,
        );
        assert!(
            text.starts_with("Context") && text.contains("一\n二") && text.contains("into Italian")
        );
        assert!(
            instructions(Voice::General, None, Language::Korean, Language::Italian)
                .contains("意大利语")
        );
    }
}
