#[cfg(feature = "sqlite")]
pub mod agent_cli;
pub mod audio_archive;
pub mod config;
pub mod engine;
pub mod events;
pub mod memory;
pub mod paths;
pub mod protocol;
pub mod schema;
pub mod skill_registrar;
pub mod storage;
pub mod styles;
pub mod utterance;
pub mod vad;

pub use audio_archive::{
    decode_audio_bytes_to_mono_f32, decode_wav_pcm16, encode_wav_pcm16, f32_to_i16_pcm,
    validate_ogg_opus, wrap_opus_packets_in_ogg, AudioArchiveError, CaptureApplication,
    CaptureProfile, DecodedAudio, OggOpusInfo,
};
pub use config::{
    assert_valid_config_key, AsrConfig, AsrMode, AudioConfig, ConfigError, DoraVoiceConfig,
    GitHubConfig, LlmConfig, MemoryConfig, RefineMode, StylesConfig, UiConfig,
    DORAVOICE_CONFIG_SCHEMA,
};
pub use engine::{
    validate_local_model_dir, AsrWorkerEngine, DashScopePartialSentence, DashScopeWsConfig,
    EngineError, SherpaOnnxConfig, SpeechSwiftConfig, TranscribeInput, TranscribeOutput,
    DASHSCOPE_STREAM_CHUNK_BYTES, DEFAULT_DASHSCOPE_MODEL, DEFAULT_DASHSCOPE_WS_URL,
};
pub use events::{
    align_within_window, append_event, append_speech_event, encode_bounded_event_line,
    is_blacklisted_app, read_events, redact_sensitive_text, speech_event_from_utterance,
    DeicticCalloutFocus, DeicticFocusResult, EventsError, PersonalContextEvent,
    PersonalContextHabit, PersonalContextScene, DORAVOICE_EVENT_MAX_BYTES,
    PERSONAL_CONTEXT_SCHEMA,
};
pub use memory::{MemoryReplacement, MemoryStore, PendingSuggestion, ReplacementKind};
pub use paths::{
    append_atomic_line, ensure_private_dir, real_user_home_dir, set_private_file_permissions,
    write_atomic_private, DoraVoicePaths, PathError,
};
pub use skill_registrar::{
    SkillHostDefinition, SkillSelfRegistrar, SkillSymlinkState, SkillSyncOptions, SkillSyncReport,
    SkillTargetAction, SkillTargetResult, KNOWN_SKILL_HOSTS, MANAGED_BY_VALUE, SKILL_SENTINEL_LINE,
    SKILL_SHELL_MAX_BYTES, SKILL_SHELL_SCHEMA,
};
pub use protocol::{
    encode_frame_bytes, read_frame, write_frame, ProtocolError, WorkerEngineKind, WorkerRequest,
    WorkerResponse, WorkerSegment, MAX_FRAME_BYTES, MAX_JSON_BYTES, MAX_PCM_BYTES,
};
pub use schema::{SQLITE_DDL, SQLITE_PRAGMAS};
#[cfg(feature = "sqlite")]
pub use storage::SqliteStorageEngine;
pub use storage::{
    DerivedTranscriptPatch, ExportFormat, ExportOptions, InsertOutcome, LexiconEntry, LexiconFile,
    RebuildResult, SearchOptions, StorageEngine, StorageError, WindowOptions,
};
pub use styles::{clean_with_style, style_for_app_id, CleanResult, StyleMode, StyleOptions};
pub use utterance::{
    AudioTier, DoraVoiceUtterance, HandoffSnapshot, StatsLastUtterance, StatsLedger,
    StatsLifetimeBucket, StatsTodayBucket, UtteranceAudioMeta, UtteranceCounts, UtteranceCues,
    UtteranceDerivation, UtteranceDevice, UtteranceDeviceKind, UtteranceError,
    UtteranceOutputAction, UtteranceScene, UtteranceSceneState, UtteranceSegment,
    DORAVOICE_HANDOFF_SCHEMA, DORAVOICE_LEXICON_SCHEMA, DORAVOICE_STATS_SCHEMA,
    DORAVOICE_UTTERANCE_SCHEMA,
};
pub use vad::{analyze_pcm_i16, analyze_wav_bytes, AdaptiveVadConfig, VadReport};
