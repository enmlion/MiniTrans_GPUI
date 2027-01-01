pub(crate) struct PlaybackKey {
    pub text: String,
    pub sentence_generation: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TogglePlayback {
    Started,
    Stopped,
}

pub(crate) fn toggle_playback(
    active_key: Option<&PlaybackKey>,
    text: &str,
    sentence_generation: Option<u64>,
) -> TogglePlayback {
    // The sentence button survives streaming updates. Other windows can still
    // stop the same audio by matching the text that was actually spoken.
    if active_key.is_some_and(|active| {
        if let (Some(active), Some(requested)) = (active.sentence_generation, sentence_generation) {
            active == requested
        } else {
            active.text == text.trim()
        }
    }) {
        TogglePlayback::Stopped
    } else {
        TogglePlayback::Started
    }
}

#[cfg(test)]
mod tests {
    use super::{PlaybackKey, TogglePlayback, toggle_playback};

    #[test]
    fn speech_toggle_tracks_the_sentence_task_and_cross_window_audio() {
        let key = PlaybackKey {
            text: "Can you".into(),
            sentence_generation: Some(1),
        };
        assert_eq!(
            toggle_playback(Some(&key), "Can you help?", Some(1)),
            TogglePlayback::Stopped
        );
        assert_eq!(
            toggle_playback(Some(&key), "Can you", Some(2)),
            TogglePlayback::Started
        );
        assert_eq!(
            toggle_playback(Some(&key), " Can you ", None),
            TogglePlayback::Stopped
        );
        assert_eq!(
            toggle_playback(Some(&key), "another word", None),
            TogglePlayback::Started
        );
    }
}

#[cfg(windows)]
mod native {
    use rodio::{
        Decoder, OutputStream, OutputStreamBuilder, Sink, Source,
        cpal::{
            platform::{WasapiDevice, WasapiHost},
            traits::HostTrait,
        },
        mixer::Mixer,
        source::Zero,
    };
    use std::{
        io::Cursor,
        ptr::{null, null_mut},
        sync::{
            Arc, Mutex, MutexGuard, TryLockError,
            atomic::{AtomicBool, Ordering},
            mpsc::{self, Sender},
        },
        thread,
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Media::Speech::{
                ISpObjectTokenCategory, ISpVoice, SPCAT_VOICES, SPF_ASYNC, SPF_IS_NOT_XML,
                SPF_PURGEBEFORESPEAK, SPRS_DONE, SPRS_IS_SPEAKING, SPVOICESTATUS,
                SpObjectTokenCategory, SpVoice,
            },
            System::Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
            },
        },
        core::{PCWSTR, w},
    };

    const POLL_INTERVAL: Duration = Duration::from_millis(20);
    const COLD_WINDOW: Duration = Duration::from_secs(1);
    const COLD_SILENCE: Duration = Duration::from_millis(400);
    const TAIL_SILENCE: Duration = Duration::from_millis(120);
    const STALL_TIMEOUT: Duration = Duration::from_secs(5);
    static AUDIO_OUTPUT: Mutex<()> = Mutex::new(());

    #[derive(Clone)]
    struct PlaybackOutput {
        mixer: Mixer,
        opened_at: Instant,
        failed: Arc<AtomicBool>,
    }

    impl PlaybackOutput {
        fn lead_silence(&self, requested_at: Instant) -> Duration {
            // Compare the click time, even if synthesis took longer than the cold window.
            if requested_at.saturating_duration_since(self.opened_at) < COLD_WINDOW {
                COLD_SILENCE
            } else {
                Duration::ZERO
            }
        }
    }

    struct Endpoint {
        device: WasapiDevice,
        _stream: OutputStream,
        output: PlaybackOutput,
    }

    fn ensure_output(endpoint: &mut Option<Endpoint>) -> Result<PlaybackOutput, String> {
        let Some(device) = WasapiHost::new()
            .ok()
            .and_then(|host| host.default_output_device())
        else {
            *endpoint = None;
            return Err("找不到可用的音频输出设备。".into());
        };
        if let Some(current) = endpoint
            && current.device == device
            && !current.output.failed.load(Ordering::Acquire)
        {
            return Ok(current.output.clone());
        }

        *endpoint = None;
        let failed = Arc::new(AtomicBool::new(false));
        let stream_failed = Arc::clone(&failed);
        let mut stream = OutputStreamBuilder::from_device(device.clone().into())
            .map_err(|_| "找不到可用的音频输出设备。")?
            .with_error_callback(move |_| stream_failed.store(true, Ordering::Release))
            .open_stream_or_fallback()
            .map_err(|_| "无法打开音频输出设备。")?;
        stream.log_on_drop(false);

        // WASAPI pulls this infinite source even when no utterance is queued.
        // Keep it outside the finite speech sink so it cannot extend Playing.
        let config = stream.config();
        stream
            .mixer()
            .add(Zero::new(config.channel_count(), config.sample_rate()));
        let output = PlaybackOutput {
            mixer: stream.mixer().clone(),
            opened_at: Instant::now(),
            failed,
        };
        *endpoint = Some(Endpoint {
            device,
            _stream: stream,
            output: output.clone(),
        });
        Ok(output)
    }

    type OutputRequest = Sender<Result<PlaybackOutput, String>>;
    static OUTPUT_REQUESTS: Mutex<Option<Sender<OutputRequest>>> = Mutex::new(None);

    pub struct OutputGuard(Option<thread::JoinHandle<()>>);

    pub fn start_output() -> OutputGuard {
        let (sender, requests) = mpsc::channel::<OutputRequest>();
        let worker = thread::Builder::new()
            .name("tts-output".into())
            .spawn(move || {
                // Keep WASAPI device access and destruction on the same COM thread.
                let mut endpoint = None;
                let _ = ensure_output(&mut endpoint);
                for reply in requests {
                    let _ = reply.send(ensure_output(&mut endpoint));
                }
            })
            .ok();
        *OUTPUT_REQUESTS.lock().unwrap() = Some(sender);
        OutputGuard(worker)
    }

    impl Drop for OutputGuard {
        fn drop(&mut self) {
            // The only sender lives here. Closing it wakes the idle owner immediately.
            OUTPUT_REQUESTS.lock().unwrap().take();
            if let Some(worker) = self.0.take() {
                let _ = worker.join();
            }
        }
    }

    fn request_output() -> Result<PlaybackOutput, String> {
        let (reply, response) = mpsc::channel();
        let unavailable = "Windows 朗读播放器不可用。";
        OUTPUT_REQUESTS
            .lock()
            .unwrap()
            .as_ref()
            .ok_or(unavailable)?
            .send(reply)
            .map_err(|_| unavailable)?;
        response.recv().map_err(|_| unavailable)?
    }

    fn wait_for_output(cancelled: &AtomicBool) -> Result<Option<MutexGuard<'static, ()>>, String> {
        while !cancelled.load(Ordering::Acquire) {
            match AUDIO_OUTPUT.try_lock() {
                Ok(guard) => return Ok(Some(guard)),
                Err(TryLockError::WouldBlock) => thread::sleep(POLL_INTERVAL),
                Err(TryLockError::Poisoned(_)) => return Err("Windows 朗读播放器不可用。".into()),
            }
        }
        Ok(None)
    }

    pub fn play_mp3(
        bytes: Vec<u8>,
        cancelled: &AtomicBool,
        requested_at: Instant,
        started: impl FnOnce(),
    ) -> Result<(), String> {
        let Some(_output) = wait_for_output(cancelled)? else {
            return Ok(());
        };
        let audio = Decoder::new_mp3(Cursor::new(bytes)).map_err(|_| "无法解码 MP3 音频。")?;
        let tail = Zero::new(audio.channels(), audio.sample_rate()).take_duration(TAIL_SILENCE);
        let output = request_output()?;
        let audio_started = Arc::new(AtomicBool::new(false));
        let marker = Arc::clone(&audio_started);
        // periodic_access runs on the first sample. Wrap it inside the delay so
        // pre-roll cannot start the waveform, even when the voice is very short.
        let audio = audio
            .periodic_access(Duration::from_secs(1), move |_| {
                marker.store(true, Ordering::Release)
            })
            .delay(output.lead_silence(requested_at));

        // Connect only after both sources are queued so the device cannot run
        // out of samples between the last syllable and the trailing silence.
        let (sink, queue) = Sink::new();
        sink.append(audio);
        sink.append(tail);
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        output.mixer.add(queue);

        let mut started = Some(started);
        let mut position = Duration::ZERO;
        let mut last_progress = Instant::now();
        loop {
            if cancelled.load(Ordering::Acquire) {
                sink.stop();
                return Ok(());
            }
            if output.failed.load(Ordering::Acquire) {
                return Err("音频输出设备播放失败。".into());
            }
            if audio_started.load(Ordering::Acquire)
                && let Some(notify) = started.take()
            {
                notify();
            }
            if sink.empty() {
                return Ok(());
            }
            let current = sink.get_pos();
            if current != position {
                position = current;
                last_progress = Instant::now();
            } else if last_progress.elapsed() >= STALL_TIMEOUT {
                output.failed.store(true, Ordering::Release);
                return Err("音频输出设备未响应。".into());
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    pub fn speak_system(
        text: &str,
        british: bool,
        rate: f32,
        cancelled: &AtomicBool,
        requested_at: Instant,
        started: impl FnOnce(),
    ) -> Result<(), String> {
        let Some(_output) = wait_for_output(cancelled)? else {
            return Ok(());
        };
        // This worker initializes COM for itself and drops all SAPI objects before uninitializing.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|_| "无法初始化 Windows 系统朗读。")?;
        let _com = ComApartment;
        let voice: ISpVoice = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL) }
            .map_err(|_| "Windows 系统语音引擎不可用。")?;
        choose_system_voice(&voice, text, british);

        let rate_adjustment = (10.0 * rate.log2()).round().clamp(-10.0, 10.0) as i32;
        unsafe { voice.SetRate(rate_adjustment) }.map_err(|_| "无法设置系统语音速度。")?;
        let text = text
            .encode_utf16()
            .filter(|unit| *unit != 0)
            .chain([0])
            .collect::<Vec<_>>();
        // SAPI renders independently. Let the running zero source warm the endpoint
        // first, but still allow SAPI when the shared stream could not be opened.
        if let Ok(output) = request_output() {
            let ready = Instant::now() + output.lead_silence(requested_at);
            while Instant::now() < ready {
                if cancelled.load(Ordering::Acquire) {
                    return Ok(());
                }
                thread::sleep(POLL_INTERVAL.min(ready.saturating_duration_since(Instant::now())));
            }
        }
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let flags = (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32;
        // The UTF-16 text lives through Speak and its text is explicitly treated as plain text.
        unsafe { voice.Speak(PCWSTR(text.as_ptr()), flags, None) }
            .map_err(|_| "无法开始系统朗读。")?;
        let mut started = Some(started);
        loop {
            if cancelled.load(Ordering::Acquire) {
                let purge = flags | SPF_PURGEBEFORESPEAK.0 as u32;
                unsafe { voice.Speak(PCWSTR(null()), purge, None) }
                    .map_err(|_| "无法停止系统朗读。")?;
                return Ok(());
            }
            let mut status = SPVOICESTATUS::default();
            unsafe { voice.GetStatus(&mut status, null_mut()) }
                .map_err(|_| "无法读取系统朗读状态。")?;
            if status.dwRunningState == SPRS_DONE.0 as u32 {
                return status
                    .hrLastResult
                    .ok()
                    .map_err(|_| "系统朗读失败。".into());
            }
            if status.dwRunningState == SPRS_IS_SPEAKING.0 as u32
                && let Some(notify) = started.take()
            {
                notify();
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    fn choose_system_voice(voice: &ISpVoice, text: &str, british: bool) {
        let has_chinese = text
            .chars()
            .any(|character| matches!(character, '\u{3400}'..='\u{9fff}'));
        let languages = if has_chinese {
            [w!("Language=804"), w!("Language=404")]
        } else if british {
            [w!("Language=809"), w!("Language=409")]
        } else {
            [w!("Language=409"), w!("Language=809")]
        };

        // Prefer an installed voice for the desired locale, retaining the system default if absent.
        unsafe {
            let Ok(category): windows::core::Result<ISpObjectTokenCategory> =
                CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)
            else {
                return;
            };
            if category.SetId(SPCAT_VOICES, false).is_err() {
                return;
            }
            for language in languages {
                if let Ok(tokens) = category.EnumTokens(language, PCWSTR(null()))
                    && let Ok(token) = tokens.Item(0)
                    && voice.SetVoice(&token).is_ok()
                {
                    return;
                }
            }
        }
    }

    struct ComApartment;

    impl Drop for ComApartment {
        fn drop(&mut self) {
            // Paired with successful CoInitializeEx on this same thread.
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(windows)]
pub use native::{play_mp3, speak_system, start_output};

#[cfg(not(windows))]
pub fn play_mp3(
    _: Vec<u8>,
    _: &std::sync::atomic::AtomicBool,
    _: std::time::Instant,
    _: impl FnOnce(),
) -> Result<(), String> {
    Err("当前平台未配置 MP3 播放器。".into())
}

#[cfg(not(windows))]
pub fn speak_system(
    _: &str,
    _: bool,
    _: f32,
    _: &std::sync::atomic::AtomicBool,
    _: std::time::Instant,
    _: impl FnOnce(),
) -> Result<(), String> {
    Err("当前平台未配置系统朗读引擎。".into())
}
