use crate::{dictionary, explanation_cache, model_client, settings_store};
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

static CACHE_GENERATION_ID: AtomicU32 = AtomicU32::new(1);
const MAX_WORD_LIST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TASK_WORDS: usize = 100_000;
const FAILED_PREVIEW_COUNT: usize = 30;
const STOPPED: &str = "批量任务已停止";

#[derive(Clone)]
pub struct CacheWordPreview {
    pub words: Arc<Vec<String>>,
    pub duplicates: usize,
    pub cached: usize,
    pub pending: usize,
}

#[derive(PartialEq, Eq)]
pub struct CacheGenerationProgress {
    pub task_id: u32,
    pub state: &'static str,
    pub total: usize,
    pub completed: usize,
    pub skipped_cached: usize,
    pub failed_count: usize,
    pub failed_preview: Vec<String>,
    pub current_words: Vec<String>,
}

struct CacheGenerationTask {
    id: u32,
    total: usize,
    words: Mutex<Option<Vec<String>>>,
    next: std::sync::atomic::AtomicUsize,
    completed: std::sync::atomic::AtomicUsize,
    skipped_cached: std::sync::atomic::AtomicUsize,
    remaining_workers: std::sync::atomic::AtomicUsize,
    paused: AtomicBool,
    stopped: AtomicBool,
    state: Mutex<&'static str>,
    failed_words: Mutex<Vec<String>>,
    current_words: Mutex<Vec<String>>,
}

#[derive(Default)]
pub struct CacheGenerationManager(Option<Arc<CacheGenerationTask>>);

impl CacheGenerationTask {
    fn progress(&self) -> CacheGenerationProgress {
        let (failed_count, failed_preview) = self
            .failed_words
            .lock()
            .map(|words| {
                (
                    words.len(),
                    words.iter().take(FAILED_PREVIEW_COUNT).cloned().collect(),
                )
            })
            .unwrap_or_default();
        CacheGenerationProgress {
            task_id: self.id,
            state: self.state.lock().map(|value| *value).unwrap_or("error"),
            total: self.total,
            completed: self.completed.load(Ordering::Acquire),
            skipped_cached: self.skipped_cached.load(Ordering::Acquire),
            failed_count,
            failed_preview,
            current_words: self
                .current_words
                .lock()
                .map(|value| value.clone())
                .unwrap_or_default(),
        }
    }

    fn check_stopped(&self) -> Result<(), String> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(STOPPED.into());
        }
        Ok(())
    }
}
fn normalize_cache_words<'a>(inputs: impl IntoIterator<Item = &'a str>) -> (Vec<String>, usize) {
    let mut seen = HashSet::new();
    let mut words = Vec::new();
    let mut duplicates = 0;
    let mut inputs = inputs.into_iter();
    let first = inputs
        .next()
        .map(|input| input.trim_start_matches('\u{feff}'));
    let parts = first
        .into_iter()
        .chain(inputs)
        .flat_map(|input| input.split(|character| matches!(character, ',' | '，' | '\r' | '\n')));
    for part in parts {
        let word = part
            .trim()
            .trim_matches(|character| matches!(character, '\'' | '"' | '“' | '”' | '‘' | '’'))
            .trim();
        if word.is_empty() {
            continue;
        }
        if seen.insert(word.to_lowercase()) {
            words.push(word.to_string());
        } else {
            duplicates += 1;
        }
    }
    (words, duplicates)
}

#[derive(Clone)]
pub struct CacheProfile {
    settings: settings_store::ApiSettings,
    direction: String,
    target_language: String,
    endpoint: String,
}

impl CacheProfile {
    pub fn load(mode: &str, direction: String, target_language: String) -> Result<Self, String> {
        let settings =
            settings_store::load(Some(mode))?.ok_or("当前 API 模式没有已保存的连接设置。")?;
        let endpoint = explanation_cache::endpoint(&settings)?;
        Ok(Self {
            settings,
            direction,
            target_language,
            endpoint,
        })
    }

    fn key(&self, word: &str) -> String {
        explanation_cache::cache_key(
            &self.settings.mode,
            &self.direction,
            "high",
            &self.settings.model,
            &self.endpoint,
            word,
        )
    }

    fn cached(&self, word: &str) -> Result<Option<String>, String> {
        explanation_cache::cached_dictionary_explanation(
            &self.settings.mode,
            &self.direction,
            &self.target_language,
            &self.settings.model,
            &self.endpoint,
            word,
        )
    }
}

pub fn preview_word_list(input: &Path, profile: &CacheProfile) -> Result<CacheWordPreview, String> {
    if !input
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
    {
        return Err("词表文件必须使用 .txt 扩展名。".into());
    }
    let file = File::open(input).map_err(|error| format!("读取词表失败：{error}"))?;
    let size = file
        .metadata()
        .map_err(|error| format!("读取词表文件信息失败：{error}"))?
        .len();
    if size > MAX_WORD_LIST_BYTES {
        return Err("词表文件超过 8 MB 限制。".into());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_WORD_LIST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取词表失败：{error}"))?;
    if bytes.len() as u64 > MAX_WORD_LIST_BYTES {
        return Err("词表文件超过 8 MB 限制。".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "词表不是有效的 UTF-8 文本。".to_string())?;
    let (words, duplicates) = normalize_cache_words([text.as_str()]);
    if words.iter().any(|word| word.len() > 128) {
        return Err("词表中存在超过 128 字节的项目。".into());
    }
    preview_cache_words(Arc::new(words), duplicates, profile)
}

pub fn preview_ecdict_word_list(
    preset: &str,
    profile: &CacheProfile,
) -> Result<CacheWordPreview, String> {
    let words = dictionary::open_default()?.preset_words(preset)?;
    let (words, duplicates) = normalize_cache_words(words.iter().map(String::as_str));
    preview_cache_words(Arc::new(words), duplicates, profile)
}

pub fn preview_cache_words(
    words: Arc<Vec<String>>,
    duplicates: usize,
    profile: &CacheProfile,
) -> Result<CacheWordPreview, String> {
    let cached = explanation_cache::count_cached_dictionary(
        &profile.settings.mode,
        &profile.direction,
        &profile.target_language,
        &profile.settings.model,
        &profile.endpoint,
        words.iter().cloned(),
    )?;
    Ok(CacheWordPreview {
        pending: words.len().saturating_sub(cached),
        words,
        duplicates,
        cached,
    })
}

impl CacheGenerationManager {
    pub fn progress(&self) -> Option<CacheGenerationProgress> {
        self.0.as_ref().map(|task| task.progress())
    }

    pub fn active(&self) -> bool {
        self.0.as_ref().is_some_and(|task| {
            task.remaining_workers.load(Ordering::Acquire) != 0
                || task
                    .state
                    .lock()
                    .is_ok_and(|state| matches!(*state, "running" | "paused" | "stopping"))
        })
    }

    pub fn retry_words(&self) -> Option<Vec<String>> {
        self.0
            .as_ref()
            .and_then(|task| task.failed_words.lock().ok().map(|words| words.clone()))
    }

    pub fn clear_finished(&mut self) {
        if !self.active() {
            self.0 = None;
        }
    }

    pub fn control(&self, action: &str) {
        let Some(task) = self.0.as_ref() else {
            return;
        };
        let Ok(mut state) = task.state.lock() else {
            return;
        };
        match (action, *state) {
            ("pause", "running") => {
                task.paused.store(true, Ordering::Release);
                *state = "paused";
            }
            ("resume", "paused") => {
                task.paused.store(false, Ordering::Release);
                *state = "running";
            }
            ("stop", "running" | "paused") => {
                task.stopped.store(true, Ordering::Release);
                task.paused.store(false, Ordering::Release);
                *state = "stopping";
            }
            _ => {}
        }
    }

    pub fn start(
        &mut self,
        profile: CacheProfile,
        words: &[String],
        concurrency: u8,
    ) -> Result<u32, String> {
        if self.active() {
            return Err("已有批量生成任务正在运行。".into());
        }
        if profile.settings.mode == "youdao" {
            return Err("批量 AI 讲解需要 OpenAI 兼容、Claude 或 Gemini 服务。".into());
        }
        if !(1..=5).contains(&concurrency) || words.len() > MAX_TASK_WORDS {
            return Err("并发数必须在 1 到 5 之间，单次词表不能超过 100,000 项。".into());
        }
        let mut seen = HashSet::new();
        let words = words
            .iter()
            .map(|word| word.trim())
            .filter(|word| {
                !word.is_empty()
                    && word.len() <= 128
                    && word.bytes().all(|byte| {
                        byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'\'' | b' ')
                    })
            })
            .filter(|word| seen.insert(word.to_lowercase()))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if words.is_empty() {
            return Err("没有可生成的英文词条。".into());
        }
        let api_key: Arc<str> = settings_store::read_key(&profile.settings.mode)?
            .filter(|key| !key.trim().is_empty())
            .ok_or("请先在「翻译服务」中配置 API 密钥。")?
            .into();
        let total = words.len();
        let workers = usize::from(concurrency).min(total);
        let id = CACHE_GENERATION_ID.fetch_add(1, Ordering::Relaxed);
        let task = Arc::new(CacheGenerationTask {
            id,
            total,
            words: Mutex::new(Some(words)),
            next: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            skipped_cached: AtomicUsize::new(0),
            remaining_workers: AtomicUsize::new(workers),
            paused: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            state: Mutex::new("running"),
            failed_words: Mutex::new(Vec::new()),
            current_words: Mutex::new(Vec::new()),
        });
        self.0 = Some(task.clone());
        for _ in 0..workers {
            let task = task.clone();
            let profile = profile.clone();
            let api_key = api_key.clone();
            thread::spawn(move || cache_generation_worker(task, profile, api_key));
        }
        Ok(id)
    }
}

fn cache_generation_worker(
    task: Arc<CacheGenerationTask>,
    profile: CacheProfile,
    api_key: Arc<str>,
) {
    loop {
        if task.stopped.load(Ordering::Acquire) {
            break;
        }
        while task.paused.load(Ordering::Acquire) && !task.stopped.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(100));
        }
        if task.stopped.load(Ordering::Acquire) {
            break;
        }
        let index = task.next.fetch_add(1, Ordering::AcqRel);
        let word = task
            .words
            .lock()
            .ok()
            .and_then(|words| words.as_ref().and_then(|words| words.get(index).cloned()));
        let Some(word) = word else {
            break;
        };
        if let Ok(mut current) = task.current_words.lock() {
            current.push(word.clone());
        }
        let cache_key = profile.key(&word);
        let result = match profile.cached(&word) {
            Ok(Some(_)) => {
                task.skipped_cached.fetch_add(1, Ordering::AcqRel);
                Ok(())
            }
            Ok(None) => generate_one_word_cache(&task, &profile, &api_key, &word, &cache_key),
            Err(error) => Err(error),
        };
        let result_completed = result.is_ok();
        if let Err(error) = result {
            let cancelled_by_stop = task.stopped.load(Ordering::Acquire) && error == STOPPED;
            if !cancelled_by_stop {
                if let Ok(mut failed) = task.failed_words.lock() {
                    failed.push(word.clone());
                }
            }
        }
        if let Ok(mut current) = task.current_words.lock() {
            current.retain(|item| item != &word);
        }
        if !task.stopped.load(Ordering::Acquire) || result_completed {
            task.completed.fetch_add(1, Ordering::AcqRel);
        }
    }
    if task.remaining_workers.fetch_sub(1, Ordering::AcqRel) == 1 {
        let next_state = if task.stopped.load(Ordering::Acquire) {
            "stopped"
        } else {
            "completed"
        };
        if let Ok(mut state) = task.state.lock() {
            *state = next_state;
        }
        if let Ok(mut words) = task.words.lock() {
            *words = None;
        }
    }
}

fn generate_one_word_cache(
    task: &CacheGenerationTask,
    profile: &CacheProfile,
    api_key: &str,
    word: &str,
    cache_key: &str,
) -> Result<(), String> {
    let settings = &profile.settings;
    let prompt = dictionary::explanation_prompt(false);
    for attempt in 0..3 {
        task.check_stopped()?;
        let mut response = String::new();
        let result = model_client::stream_translation_with_cancel(
            &settings.mode,
            &settings.host,
            &settings.path,
            &settings.model,
            false,
            &prompt,
            word,
            api_key,
            || task.check_stopped(),
            |delta| response.push_str(&delta),
        );
        task.check_stopped()?;
        match result {
            Ok(()) if !response.trim().is_empty() => {
                return explanation_cache::save_explanation(cache_key, word, response.trim());
            }
            Ok(()) if attempt == 2 => return Err("AI 未返回有效讲解。".into()),
            Err(error)
                if attempt == 2
                    || !["429", "超时", "无法连接", "连接失败"]
                        .iter()
                        .any(|text| error.contains(text)) =>
            {
                return Err(error);
            }
            _ => {}
        }
        for _ in 0..(5 << attempt) {
            task.check_stopped()?;
            thread::sleep(Duration::from_millis(100));
        }
    }
    Err("AI 未返回有效讲解。".into())
}
