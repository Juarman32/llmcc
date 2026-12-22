// Tipos espejo de llmcc-core (serde) y llamadas a los comandos Tauri.
import { invoke } from "@tauri-apps/api/core";

export type CacheType = "f16" | "bf16" | "f32" | "q8_0" | "q5_1" | "q5_0" | "q4_1" | "q4_0" | "iq4_nl" | "f8_e4m3";
export type GpuLayers = { mode: "auto" } | { mode: "all" } | { mode: "count"; value: number };

export interface GpuInfo {
  name: string; vendor: string; dedicated_vram: number; shared_memory: number;
  dedicated_used: number | null; integrated: boolean; source: string;
}
export interface HardwareReport {
  os: string;
  cpu: { brand: string; physical_cores: number | null; logical_cores: number; features: string[] };
  memory: { total: number; available: number; swap_total: number; swap_used: number };
  gpus: GpuInfo[];
  disks: { mount_point: string; total: number; available: number }[];
  recommended_backend: string; backend_reason: string; warnings: string[];
}
export interface ModelInfo {
  files: string[]; file_size_bytes: number; architecture: string; name: string | null;
  quantization: string | null; n_params: number; context_length: number | null; n_layer: number;
  n_embd: number; n_head_kv: number[]; expert_count: number | null; sliding_window: number | null;
  has_chat_template: boolean; warnings: string[];
}
export interface EstimateParams {
  n_ctx: number; gpu_layers: GpuLayers; cache_type_k: CacheType; cache_type_v: CacheType;
  n_batch: number; n_ubatch: number; flash_attn: boolean; n_parallel: number; n_cpu_moe: number;
  swa_full: boolean; kv_offload: boolean; mmap: boolean;
}
export interface Split { ram: number; vram: number }
export interface Estimate {
  n_ctx: number; gpu_layers: number; n_layer: number; weights: Split; kv_cache: Split;
  compute: Split; overhead: Split; total: Split; confidence: "high" | "medium" | "low"; notes: string[];
}
export type Verdict = "comfortable" | "tight" | "needs_focus" | "vram_overflow" | "not_recommended";
export interface Assessment {
  verdict: Verdict; summary: string; ram_left: number; vram_left: number | null;
  suggested_gpu_layers: number | null;
}
export interface Simulation {
  estimate: Estimate; assessment: Assessment; sweep: [Estimate, Assessment][]; command_line: string;
  budget: {
    ram_total: number; ram_available: number; vram_total: number | null; vram_available: number | null;
    unified_memory: boolean;
  };
  assumptions: {
    gpu_backend_overhead: number; cpu_process_overhead: number; vram_margin: number; ram_margin: number; os_floor: number;
  };
  calibration: Calibration | null;
  issues: Issue[];
  advice: Advice[];
  rules: RulesReport;
}
export type RuleSeverity = "info" | "warning" | "error";
export type RuleFix = { kind: string; value?: unknown };
export type RuleFinding = { id: string; severity: RuleSeverity; title: string; detail: string; fixes: RuleFix[] };
export type RulesReport = { findings: RuleFinding[]; errors: number; warnings: number };
export type LoadFacts = { offloaded: [number, number] | null; slots: number | null; ctx: number | null; cache_k: string | null; gpu_buffers: number };
export type LoadCheck = { at: number; model: string; expect: Record<string, unknown>; facts: LoadFacts; findings: RuleFinding[] };
/** Insignia de la malla de reglas. */
export function rulesBadge(r: RulesReport | null | undefined): { text: string; cls: string } {
  if (!r) return { text: "Sin revisar", cls: "outline" };
  if (r.errors) return { text: `${r.errors} error${r.errors > 1 ? "es" : ""}${r.warnings ? ` · ${r.warnings} aviso${r.warnings > 1 ? "s" : ""}` : ""}`, cls: "bad" };
  if (r.warnings) return { text: `${r.warnings} aviso${r.warnings > 1 ? "s" : ""}`, cls: "warn" };
  return { text: "Configuración verificada", cls: "ok" };
}
export interface Advice {
  id: string; title: string; cost: string; saves_vram: number; saves_ram: number; fits: boolean;
  params: EstimateParams | null;
}
export type PrecisionSource = "exact" | "file" | "formula" | "calibrated";
export interface PrecisionComponent {
  id: string; label: string; vram: number; ram: number; source: PrecisionSource; low: number; high: number; note: string | null;
}
export interface FitDevice { name: string; model: number; context: number; compute: number }
export interface Precision {
  components: PrecisionComponent[]; vram_low: number; vram_high: number;
  fit: { devices: FitDevice[]; host: FitDevice; engine: string | null } | null;
  measure: boolean; reasons: string[];
  moe: { experts_vram: number; experts_ram: number; dense_vram: number; dense_ram: number; layers_experts_cpu: number; layers: number } | null;
}
export interface ComponentError { id: string; label: string; estimated: number; measured: number }
export interface LastRunError {
  run_id: number; started_at: number;
  error: { components: ComponentError[]; worst: string | null; incomplete: boolean; estimated_total: number; measured_total: number | null };
}
export type Scope = "server" | "load" | "generation" | "agent";
export type Group = "network" | "model" | "gpu" | "context" | "cpu" | "sampling" | "slots" | "chat"
  | "multimodal" | "speculative" | "agent" | "logging" | "other";
export type ParamKind = "flag" | "toggle" | "int" | "float" | "choice" | "path" | "text";
export type ParamStatus = { kind: "editable" } | { kind: "simple" } | { kind: "managed"; reason: string }
  | { kind: "excluded"; reason: string } | { kind: "removed" };
export interface Param {
  key: string; flags: string[]; negatives: string[]; kind: ParamKind; placeholder: string | null; choices: string[];
  optional_value: boolean; min: number | null; max: number | null; default: string | null; help: string; env: string | null;
  section: string; group: Group; scope: Scope; status: ParamStatus; per_request: boolean; secret: boolean;
}
export interface Catalog { version: string | null; params: Param[] }
export type Options = Record<string, string>;
export type ProfileOptions = Partial<Record<Scope, Options>>;
export interface Issue { level: "info" | "warning" | "error"; flag: string; message: string }
export const scopeText: Record<Scope, string> = { server: "Servidor", load: "Carga", generation: "Generación", agent: "Agente" };
export const groupText: Record<Group, string> = {
  network: "Servidor y red", model: "Carga del modelo", gpu: "GPU y reparto", context: "Contexto y KV cache",
  cpu: "CPU e hilos", sampling: "Muestreo y generación", slots: "Slots y caché de prompts",
  chat: "Plantilla y razonamiento", multimodal: "Multimodal", speculative: "Decodificación especulativa",
  agent: "Herramientas y agente", logging: "Registro", other: "Otros",
};
export const groupOrder: Group[] = ["context", "gpu", "model", "cpu", "sampling", "chat", "agent", "slots", "network",
  "multimodal", "speculative", "logging", "other"];
export function flattenOptions(o: ProfileOptions | undefined): Options {
  return Object.assign({}, o?.server, o?.load, o?.generation, o?.agent);
}
export type TaskId = "chat" | "code" | "writing" | "reasoning" | "agent" | "vision";
export interface TaskPlan {
  task: TaskId; label: string; name: string; purpose: string; available: boolean; params: EstimateParams;
  options: ProfileOptions; estimate: Estimate; assessment: Assessment; notes: string[];
}
export interface ImportChange { field: string; before: string | null; after: string | null }
export interface ImportPreview {
  imported: {
    file: { profile: { name: string; task: string | null; description: string | null; engine_version: string | null;
      model: { file: string; repository: string | null; quantization: string | null; name: string | null } };
      hardware: { gpu: string | null; vram_gb: number | null; cpu: string | null; ram_gb: number | null } | null;
      benchmark: { generation_tokens_per_second: number | null; prompt_tokens_per_second: number | null; verified_locally: boolean } | null };
    params: EstimateParams; options: ProfileOptions; warnings: string[];
  } | null;
  errors: string[]; model: ModelRecord | null; replaces: boolean; changes: ImportChange[];
  adapted: { params: EstimateParams; estimate: Estimate; assessment: Assessment; fits: boolean; notes: string[] } | null;
}
export type Calibration = { backend: string; runs: number; default_overhead: number; overhead: number; clamped: boolean };
export type CalSample = { run_id: number; backend: string; estimated: number; real: number; buffers: number };
export type BackendStats = { backend: string; runs: number; median_error: number; worst_error: number; median_overhead: number };
export type CalStatus = { enabled: boolean; stats: BackendStats[]; applied: Calibration | null; recent: CalSample[] };
export type EngineState =
  | { state: "starting" } | { state: "loading" } | { state: "ready" } | { state: "stopping" }
  | { state: "exited"; code: number | null; requested: boolean };
export interface EngineSnapshot {
  state: EngineState; pid: number | null; base_url: string; command_line: string;
  measured: { by_buffer: Record<string, Record<string, number>>; offloaded_layers: [number, number] | null };
  props: unknown;
}

export interface ModelRecord {
  id: number; path: string; parts: string[]; size_bytes: number; mtime: number; name: string | null;
  architecture: string; quantization: string | null; n_params: number; n_layer: number;
  context_length: number | null; expert_count: number | null; has_chat_template: boolean;
  mmproj: string | null; hf_repo: string | null; hf_file: string | null; missing: boolean; draft: boolean;
  added_at: number; updated_at: number;
}
export interface Profile {
  id: number; model_id: number; name: string; params: EstimateParams; port: number; options: ProfileOptions;
  task: string | null; created_at: number; updated_at: number;
}
export interface Run {
  id: number; model_id: number | null; profile_id: number | null; model_path: string; command_line: string;
  params: EstimateParams; estimate: Estimate | null; engine_version: string | null; started_at: number;
  ended_at: number | null; exit_code: number | null; requested_stop: boolean | null;
  measured: EngineSnapshot["measured"] | null; proc_vram: number | null;
}
export interface LibraryEntry {
  model: ModelRecord; profiles: Profile[]; last_run: Run | null; runs: number;
  fit: { profile: string | null; params: EstimateParams; estimate: Estimate; assessment: Assessment } | null;
  error: string | null;
}
export interface ScanReport {
  dirs: string[]; found: number; added: number; updated: number; unchanged: number; missing: number;
  mmproj_paired: number; errors: [string, string][];
}
export interface ModelDirs { dirs: string[]; custom: boolean; defaults: string[] }

export interface EngineInstall {
  path: string; version: string | null; build: number | null; backends: string[]; managed: boolean; source: string;
  problem?: string | null;
}
export interface ReleaseAsset { name: string; size: number; browser_download_url: string; digest: string | null }
export interface EnginePackage { tag: string; build: number; backend: string; main: ReleaseAsset; extra: ReleaseAsset[]; total_size: number }
export interface InstallStatus {
  tag: string; backend: string; done: number; total: number; finished: boolean; error: string | null; install: EngineInstall | null;
}
export interface GpuProcess {
  pid: number; name: string; dedicated: number; shared: number; llama_server: boolean; port: number | null; managed: boolean; system: boolean;
}
export interface Preflight { gpu_processes: GpuProcess[]; other_servers: GpuProcess[]; port_free: boolean; warnings: string[]; notes?: string[]; watchdogs?: string[] }

export interface HfRepo {
  id: string; author: string | null; downloads: number; likes: number; last_modified: string | null; license: string | null; gated: boolean;
}
export interface HfFile { path: string; size: number; sha256: string | null }
export interface HfQuant { quant: string; files: HfFile[]; total_size: number; mmproj: boolean }
export interface HfFit { estimate: Estimate; assessment: Assessment; context_length: number | null; architecture: string }
export interface HfJob {
  repo: string; quant: string; done: number; total: number; finished: boolean; error: string | null; model_id: number | null;
}

/** Un archivo de registro (LLMCC, cada llama-server o el router de Hermes). */
export interface LogFile { name: string; path: string; group: "llmcc" | "llama-server" | "router"; size: number; modified: number }

/** Apunta en el registro de LLMCC lo que ve el usuario (errores y avisos). */
export function logUi(kind: "error" | "aviso", msg: string) {
  invoke("log_event", { source: `interfaz:${kind}`, msg }).catch(() => {});
}

export const api = {
  /** Abre un enlace http(s) en el navegador predeterminado. */
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  hardware: () => invoke<HardwareReport>("hardware"),
  inspectModel: (path: string) => invoke<ModelInfo>("inspect_model", { path }),
  simulate: (path: string, params: EstimateParams, hardware: HardwareReport, gpuIndex: number | null, server: string | null, port: number,
    options: Options = {}) =>
    invoke<Simulation>("simulate", { path, params, hardware, gpuIndex, server, port, options }),
  paramCatalog: (server: string) => invoke<Catalog>("param_catalog", { server }),
  taskPlans: (path: string, hardware: HardwareReport, gpuIndex: number | null, server: string | null) =>
    invoke<TaskPlan[]>("task_plans", { path, hardware, gpuIndex, server }),
  profileExport: (profileId: number, dest: string, withBenchmark: boolean, sha256: boolean, includePrivate: boolean,
    hardware: HardwareReport, server: string | null) =>
    invoke<string>("profile_export", { profileId, dest, withBenchmark, sha256, includePrivate, hardware, server }),
  profileImportPreview: (path: string, modelId: number | null, hardware: HardwareReport, gpuIndex: number | null, server: string | null) =>
    invoke<ImportPreview>("profile_import_preview", { path, modelId, hardware, gpuIndex, server }),
  profileImportApply: (path: string, modelId: number, name: string, hardware: HardwareReport, gpuIndex: number | null, server: string | null) =>
    invoke<Profile[]>("profile_import_apply", { path, modelId, name, hardware, gpuIndex, server }),
  findServer: () => invoke<string | null>("find_server"),
  startEngine: (server: string, model: string, params: EstimateParams, gpuLayers: number, port: number,
    profileId: number | null, estimate: Estimate | null, options: Options = {}, acceptRules = false) =>
    invoke<EngineSnapshot>("start_engine", { server, model, params, gpuLayers, port, profileId, estimate, options, acceptRules }),
  rulesApply: (params: EstimateParams, options: Options, fixes: RuleFix[]) =>
    invoke<{ params: EstimateParams; options: Options }>("rules_apply", { params, options, fixes }),
  rulesLastLoad: () => invoke<LoadCheck | null>("rules_last_load"),
  libraryRules: (hardware: HardwareReport, gpuIndex: number | null, server: string | null) =>
    invoke<Record<string, RulesReport>>("library_rules", { hardware, gpuIndex, server }),
  focusHistory: () => invoke<FocusSession[]>("focus_history"),
  relaunchAdmin: () => invoke<void>("relaunch_admin"),
  engineStatus: () => invoke<EngineSnapshot | null>("engine_status"),
  precision: (path: string, params: EstimateParams, hardware: HardwareReport, gpuIndex: number | null, server: string | null) =>
    invoke<Precision>("precision", { path, params, hardware, gpuIndex, server }),
  lastRunError: (path: string) => invoke<LastRunError | null>("last_run_error", { path }),
  /** VRAM dedicada real del proceso llama-server (PDH en Windows), en bytes. */
  engineGpuMemory: () => invoke<number | null>("engine_gpu_memory"),
  engineLogs: (last: number) => invoke<string[]>("engine_logs", { last }),
  stopEngine: () => invoke<void>("stop_engine"),
  openChat: (url: string) => invoke<void>("open_chat", { url }),

  libraryEntries: (hardware: HardwareReport, gpuIndex: number | null) =>
    invoke<LibraryEntry[]>("library_entries", { hardware, gpuIndex }),
  libraryScan: () => invoke<ScanReport>("library_scan"),
  libraryRegister: (path: string) => invoke<number>("library_register", { path }),
  libraryForget: (id: number) => invoke<void>("library_forget", { id }),
  modelDirs: () => invoke<ModelDirs>("model_dirs"),
  setModelDirs: (dirs: string[] | null) => invoke<void>("set_model_dirs", { dirs }),
  savedServerPath: () => invoke<string | null>("saved_server_path"),
  profiles: (modelId: number) => invoke<Profile[]>("profiles", { modelId }),
  saveProfile: (modelId: number, name: string, params: EstimateParams, port: number, options: Options = {},
    task: string | null = null, server: string | null = null) =>
    invoke<Profile[]>("save_profile", { modelId, name, params, port, options, task, server }),
  deleteProfile: (id: number) => invoke<void>("delete_profile", { id }),
  runs: (modelId: number | null, limit: number) => invoke<Run[]>("runs", { modelId, limit }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),

  enginesDetect: () => invoke<EngineInstall[]>("engines_detect"),
  enginesScan: () => invoke<EngineInstall[]>("engines_scan"),
  enginesAvailable: (recommended: string) => invoke<EnginePackage[]>("engines_available", { recommended }),
  engineInstall: (pkg: EnginePackage) => invoke<void>("engine_install", { package: pkg }),
  engineInstallStatus: () => invoke<InstallStatus | null>("engine_install_status"),
  engineInstallCancel: () => invoke<void>("engine_install_cancel"),
  engineInstallClear: () => invoke<void>("engine_install_clear"),
  engineRemove: (path: string) => invoke<void>("engine_remove", { path }),
  hfSearch: (query: string) => invoke<HfRepo[]>("hf_search", { query }),
  hfQuants: (repo: string) => invoke<HfQuant[]>("hf_quants", { repo }),
  hfFit: (repo: string, quant: HfQuant, params: EstimateParams, hardware: HardwareReport, gpuIndex: number | null) =>
    invoke<HfFit>("hf_fit", { repo, quant, params, hardware, gpuIndex }),
  hfDownload: (repo: string, quant: HfQuant) => invoke<void>("hf_download", { repo, quant }),
  hfDownloadStatus: () => invoke<HfJob | null>("hf_download_status"),
  hfDownloadCancel: () => invoke<void>("hf_download_cancel"),
  hfDownloadClear: () => invoke<void>("hf_download_clear"),
  recommendQuant: (candidates: { quant: string; size: number; verdict: Verdict; full_gpu?: boolean }[], ctxLabel: string) =>
    invoke<{ quant: string; reason: string } | null>("recommend_quant", { candidates, ctxLabel }),
  hfHasToken: () => invoke<boolean>("hf_has_token"),
  hfSetToken: (token: string | null) => invoke<void>("hf_set_token", { token }),
  modelScenarios: (path: string, params: EstimateParams, hardware: HardwareReport, gpuIndex: number | null) =>
    invoke<ScenarioSet>("model_scenarios", { path, params, hardware, gpuIndex }),
  hfScenarios: (repo: string, quant: HfQuant, params: EstimateParams, hardware: HardwareReport, gpuIndex: number | null) =>
    invoke<ScenarioSet>("hf_scenarios", { repo, quant, params, hardware, gpuIndex }),
  hfCompare: (repo: string, quant: HfQuant, params: EstimateParams, hardware: HardwareReport, gpuIndex: number | null) =>
    invoke<QuantRow>("hf_compare", { repo, quant, params, hardware, gpuIndex }),
  engineMonitor: () => invoke<MonitorView | null>("engine_monitor"),
  engineBench: () => invoke<Bench>("engine_bench"),
  saveBenchmark: (hardware: unknown, notes: string | null) => invoke<number>("save_benchmark", { hardware, notes }),
  benchmarks: (modelId: number | null) => invoke<Benchmark[]>("benchmarks", { modelId }),
  focusPreview: (model: FocusModel | null) => invoke<FocusView>("focus_preview", { model }),
  focusImpact: (model: FocusModel, ram: number, vram: number) => invoke<Impact>("focus_impact", { model, ram, vram }),
  focusSetRule: (app: string, action: FocusAction | null) => invoke<void>("focus_set_rule", { app, action }),
  focusActivate: (pids: number[], waitSecs: number, power: boolean, raiseEngine: boolean,
    level: FocusLevel = "soft", reserveCore = false, services: string[] | null = null, visual: boolean | null = null) =>
    invoke<FocusReport>("focus_activate", { pids, waitSecs, power, raiseEngine, level, reserveCore, services, visual }),
  focusServices: () => invoke<ServiceList>("focus_services"),
  focusAuthorize: (name: string, display: string, on: boolean) => invoke<void>("focus_authorize", { name, display, on }),
  focusStale: () => invoke<FocusSession | null>("focus_stale"),
  diagnoseLast: () => invoke<LoadDiagnosis | null>("diagnose_last"),
  diagnoseChecks: (server: string | null, model: string | null, port: number | null) =>
    invoke<DiagCheck[]>("diagnose_checks", { server, model, port }),
  diagnoseLog: (path: string) => invoke<DiagFinding[]>("diagnose_log", { path }),
  diagnoseReport: (checks: DiagCheck[], findings: DiagFinding[] | null) => invoke<string>("diagnose_report", { checks, findings }),
  logsList: () => invoke<LogFile[]>("logs_list"),
  logsRead: (path: string, maxKb?: number) => invoke<string>("logs_read", { path, maxKb: maxKb ?? null }),
  logsOpenDir: () => invoke<void>("logs_open_dir"),
  logsExport: (dest: string, extra?: string) => invoke<string>("logs_export", { dest, extra: extra ?? null }),
  focusTerminate: (pids: number[]) => invoke<FocusReport>("focus_terminate", { pids }),
  focusRestore: () => invoke<RestoreReport>("focus_restore"),
  focusLog: (limit: number) => invoke<FocusLogEntry[]>("focus_log", { limit }),
  calibrationStatus: (backend: string) => invoke<CalStatus>("calibration_status", { backend }),
  setCalibration: (enabled: boolean) => invoke<void>("set_calibration", { enabled }),
  preflight: (hardware: HardwareReport, gpuIndex: number | null, port: number) =>
    invoke<Preflight>("preflight_check", { hardware, gpuIndex, port }),
};

export type Speed = "fast" | "medium" | "slow";

// Enviar a Hermes
export interface HermesNote { severity: "error" | "warning" | "info"; text: string }
export interface HermesModel {
  id: string; profile: string; model: string; description: string; args: string[];
  ctx: number | null; managed: boolean; context_length: number | null; in_aliases: boolean; last_error?: string | null;
}
export interface HermesState {
  paths: { router_config: string; router_script: string | null; hermes_config: string | null; logs: string | null };
  engine: string | null; router_port: number; llama_port: number; key?: string | null; common: string[]; provider: string | null;
  models: HermesModel[]; overhead: { tokens: number; source: string; samples: [string, number][] };
  loaded?: { profile: string; pid: number; dedicated: number; shared: number; gpu_free?: number | null; spill?: boolean } | null;
}
export interface HermesChange {
  id: number; at: number; kind: "add" | "remove" | "update" | "strata-add" | "strata-remove"; model_id: string; router_path: string; router_backup: string;
  router_after: string; yaml_path: string | null; yaml_backup: string | null; yaml_after: string | null; undone_at: number | null;
}
export interface HermesSessionPart { name: string; kind: "system" | "tools"; chars: number; tokens: number }
export interface HermesSim {
  overhead: HermesState["overhead"];
  session: { source: string; at: string; tools: number; parts: HermesSessionPart[]; total_chars: number; total_tokens: number } | null;
  engine: string | null; loaded: HermesState["loaded"]; entries: HermesModel[];
  engine_error: string | null; engine_explained: string | null;
}
export interface HermesInfo { state: HermesState | null; running: string[] | null; changes: HermesChange[]; error: string | null; hermes_config: string | null }
export interface HermesPlan {
  kind: string; id: string; router_path: string; router_before: string; router_after: string; router_diff: string;
  yaml_path: string | null; yaml_before: string | null; yaml_after: string | null; yaml_diff: string; provider?: string | null; notes: HermesNote[];
}
export interface HermesEntry { id: string; description: string; model: string; args: string[]; context_length: number; llmcc_profile: string | null }
export interface HermesPrepared {
  entry: HermesEntry; notes: HermesNote[]; ctx: number; overhead: number; usable_ctx: number;
  estimate: Estimate; assessment: Assessment; fits: boolean; suggestions: string[]; plan: HermesPlan; engine_error?: string | null;
}
// Chat agéntico
export type AgentMode = "read_only" | "ask" | "auto";
export type ToolGroup = "files" | "web" | "terminal" | "network" | "ssh" | "services";
export type SearchEngine = { kind: "duck_duck_go" } | { kind: "searxng"; url: string } | { kind: "brave" };
export interface ChatSettings { mode: AgentMode; allowed: string[]; groups: ToolGroup[]; search: SearchEngine; temperature: number | null; mcp?: string[] }
export interface McpServer { name: string; command: string; args: string[]; env: Record<string, string>; cwd: string | null }
export interface McpTool { server: string; name: string; description: string; schema: unknown; read_only: boolean; destructive: boolean }
export interface ChatConv { id: number; title: string; updated_at: number; settings: ChatSettings }
export interface ChatItem { message: any; meta: { decision: string; ok: boolean; name: string } | null }
export interface ChatServer { base_url: string; path: string; model: string | null; n_ctx: number | null }
export type AgentEvent =
  | { type: "text"; delta: string }
  | { type: "reasoning"; delta: string }
  | { type: "tool_start"; id: string; name: string; args: any; summary: string }
  | { type: "confirm"; id: string; name: string; summary: string; preview: string; reason: string }
  | { type: "tool_end"; id: string; name: string; ok: boolean; decision: string; output: string }
  | { type: "stats"; prompt_tokens: number; completion_tokens: number; prompt_ms: number; tok_s: number }
  | { type: "done"; steps: number; finish: string };
export interface TurnStats { steps: number; prompt_tokens: number; completion_tokens: number; tok_s: number; finish: string }
export interface AuditRow { id: number; at: number; conv_id: number | null; tool: string; args: string; summary: string; decision: string; ok: boolean; ms: number }
export interface ProbeCase { name: string; ok: boolean; detail: string; calls: string[]; secs: number; tok_s: number }
export interface ProbeRow {
  id: number; at: number; model_path: string; profile: string | null; ctx: number | null; extended: boolean;
  passed: number; total: number; tok_s: number | null; report: { cases: ProbeCase[]; passed: number } | null;
}
export const chatApi = {
  probes: () => invoke<ProbeRow[]>("agent_probes"),
  mcpServers: () => invoke<McpServer[]>("mcp_servers"),
  mcpSetServers: (servers: McpServer[]) => invoke<void>("mcp_set_servers", { servers }),
  mcpTest: (server: McpServer) => invoke<{ tools: McpTool[]; tokens: number | null }>("mcp_test", { server }),
  probeRun: (extended: boolean) => invoke<ProbeRow>("agent_probe_run", { extended }),
  list: () => invoke<ChatConv[]>("chat_list"),
  create: (settings: ChatSettings | null) => invoke<number>("chat_create", { settings }),
  update: (id: number, title: string | null, settings: ChatSettings | null) => invoke<void>("chat_update", { id, title, settings }),
  remove: (id: number) => invoke<void>("chat_delete", { id }),
  messages: (id: number) => invoke<ChatItem[]>("chat_messages", { id }),
  server: () => invoke<ChatServer | null>("chat_server"),
  toolCosts: () => invoke<[ToolGroup, number][]>("chat_tool_costs"),
  systemTokens: (settings: ChatSettings) => invoke<number | null>("chat_system_tokens", { settings }),
  send: (id: number, text: string) => invoke<void>("chat_send", { id, text }),
  confirm: (callId: string, allow: boolean) => invoke<void>("chat_confirm", { callId, allow }),
  cancel: (id: number) => invoke<void>("chat_cancel", { id }),
  audit: (limit: number) => invoke<AuditRow[]>("agent_audit", { limit }),
  setBraveKey: (key: string | null) => invoke<void>("agent_set_brave_key", { key }),
};

export interface RouterStatus { dir: string | null; llmcc: boolean; pid: number | null; autostart: boolean; default_dir: string }
// LLMCC Server: Hermes en otra máquina (config.yaml por SSH).
export interface HermesRemoteConfig { host: string; port: number; user: string; router_host: string; restart_after: boolean }
export interface HostKey { line: string; key_type: string; fingerprint: string }
export interface HermesRemoteChange { id: number; at: number; host: string; path: string; backup: string; after_sha: string; added: string[]; removed: string[]; undone_at: number | null }
export interface HermesRemoteInfo { config: HermesRemoteConfig | null; public_key: string | null; setup_script: string | null; trusted: string | null; changes: HermesRemoteChange[] }
export interface HermesRemoteTest { path: string; owner: string; restart: string; validates: boolean }
export interface HermesRemotePlan { host: string; path: string; url: string; provider: string; before: string; before_sha: string; after: string; diff: string; added: string[]; removed: string[] }
export const hermesRemoteApi = {
  info: () => invoke<HermesRemoteInfo>("hermes_remote_info"),
  keygen: () => invoke<HermesRemoteInfo>("hermes_remote_keygen"),
  scan: (host: string, port: number) => invoke<HostKey[]>("hermes_remote_scan", { host, port }),
  save: (config: HermesRemoteConfig, hostKey: HostKey | null) => invoke<HermesRemoteInfo>("hermes_remote_save", { config, hostKey }),
  test: () => invoke<HermesRemoteTest>("hermes_remote_test"),
  plan: () => invoke<HermesRemotePlan>("hermes_remote_plan"),
  apply: (plan: HermesRemotePlan) => invoke<HermesRemoteChange>("hermes_remote_apply", { plan }),
  undo: (id: number) => invoke<void>("hermes_remote_undo", { id }),
  restart: () => invoke<void>("hermes_remote_restart"),
};

export const hermesApi = {
  info: () => invoke<HermesInfo>("hermes_info"),
  sim: (path: string | null) => invoke<HermesSim | null>("hermes_sim", { path }),
  setRouterDir: (dir: string | null) => invoke<void>("hermes_set_router_dir", { dir }),
  scanRouter: () => invoke<string[]>("hermes_scan_router"),
  routerStatus: () => invoke<RouterStatus>("hermes_router_status"),
  routerPorts: (avoid?: number) => invoke<[number, number]>("hermes_router_ports", { avoid: avoid ?? null }),
  routerCreate: (dir: string, server: string, routerPort: number, llamaPort: number, autostart: boolean) =>
    invoke<string | null>("hermes_router_create", { dir, server, routerPort, llamaPort, autostart }),
  routerRun: (run: boolean) => invoke<void>("hermes_router_run", { run }),
  routerAutostart: (enable: boolean) => invoke<void>("hermes_router_autostart", { enable }),
  routerSetEngine: (server: string) => invoke<void>("hermes_router_set_engine", { server }),
  prepare: (path: string, params: EstimateParams | null, options: Options | null, profileId: number | null, ctx: number | null,
    hardware: HardwareReport, gpuIndex: number | null) =>
    invoke<HermesPrepared>("hermes_prepare", { path, params, options, profileId, ctx, hardware, gpuIndex }),
  apply: (plan: HermesPlan) => invoke<HermesChange>("hermes_apply", { plan }),
  planRemove: (id: string) => invoke<HermesPlan>("hermes_plan_remove", { id }),
  undo: (id: number) => invoke<void>("hermes_undo", { id }),
};
export type Scenario = {
  id: string; name: string; summary: string; tradeoffs: string[]; params: EstimateParams;
  estimate: Estimate; assessment: Assessment; gpu_share: number; speed: Speed; feasible: boolean;
};
export type QuantRow = {
  quant: string; size: number; bits: number | null; quality: string | null; estimate: Estimate; assessment: Assessment;
  max_ctx_gpu: { kv: CacheType; ctx: number | null }[]; max_ctx_any: number | null; train_ctx: number | null;
};
export type ScenarioSet = { scenarios: Scenario[]; limits: QuantRow };
export type Sample = { t: number; ram: number | null; vram: number | null; prompt_tps: number | null; gen_tps: number | null; busy: boolean };
export type BenchProgress = { phase: "prompt" | "gen"; tokens: number; total: number; tps: number | null };
export type Bench = { prompt_tokens: number; prompt_tps: number; gen_tokens: number; gen_tps: number };
export type MonitorView = {
  model_id: number | null; samples: Sample[]; peak_ram: number | null; peak_vram: number | null;
  avg_prompt_tps: number | null; avg_gen_tps: number | null; metrics: boolean; bench: Bench | null; saved: number | null;
  deviation: number | null;
};
export type Benchmark = {
  id: number; run_id: number | null; model_id: number | null; created_at: number; params: EstimateParams;
  estimate: unknown; measured: unknown; proc_vram: number | null; prompt_tps: number | null; gen_tps: number | null;
  engine_version: string | null; hardware: unknown; notes: string | null;
};

export const GIB = 1024 ** 3;
export const gib = (b: number | null | undefined) => (b == null ? "—" : `${(b / GIB).toFixed(1)} GiB`);

export function measuredSplit(s: EngineSnapshot): Split {
  const out = { ram: 0, vram: 0 };
  for (const [dev, b] of Object.entries(s.measured.by_buffer)) {
    const total = Object.values(b).reduce((a, x) => a + x, 0);
    const host = /^CPU/i.test(dev) || /_HOST$/i.test(dev);
    if (host) out.ram += total; else out.vram += total;
  }
  return out;
}

export const verdictText: Record<Verdict, string> = {
  comfortable: "Cabe cómodamente",
  tight: "Cabe justo",
  needs_focus: "Necesita liberar RAM",
  vram_overflow: "No cabe en VRAM",
  not_recommended: "No recomendable",
};

export type FocusAction = "close" | "keep" | "ask";
export type AppGroup = {
  key: string; name: string; exe: string | null; pids: number[]; ws: number; private: number; vram: number;
  freeable_ram: number; windows: number; protected: string | null; protected_label: string | null;
  rule: FocusAction | null; action: FocusAction;
  advice: FocusAdvice | null; unsaved: boolean;
};
export type FocusAdvice = { recommend: boolean; category: string; reason: string; min_level: FocusLevel };
const levelRank: Record<FocusLevel, number> = { soft: 0, deep: 1, maximum: 2 };
/** Igual que `focus::preselected`: la regla del usuario manda; nunca protegidas ni con algo sin guardar. */
export function preselected(g: AppGroup, level: FocusLevel): boolean {
  if (g.protected) return false;
  if (g.rule === "close") return true;
  if (g.rule === "keep") return false;
  return !g.unsaved && !!g.advice?.recommend && levelRank[level] >= levelRank[g.advice.min_level];
}
export type TweakVal = { type: "bool"; value: boolean } | { type: "dword"; value: number | null } | { type: "str"; value: string | null };
export type VisualPlanItem = { key: string; label: string; why: string; current: TweakVal; target: TweakVal; changes: boolean };
export function tweakText(v: TweakVal): string {
  if (v.type === "bool") return v.value ? "activado" : "desactivado";
  if (v.value == null) return "sin definir";
  if (v.type === "dword") return v.value === 0 ? "desactivado" : v.value === 1 ? "activado" : String(v.value);
  return String(v.value);
}
export type FocusClosed = {
  id: number; app: string; pid: number; exe: string | null; args: string[]; cwd: string | null; how: string;
  closed_at: number; restored_at: number | null; restore_error: string | null;
};
export type DiagFinding = {
  problem: string; severity: "info" | "warning" | "error"; title: string; explanation: string; fixes: string[]; evidence: string | null;
};
export type DiagCheck = { id: string; label: string; status: "ok" | "warn" | "fail" | "skip"; detail: string; fix: string | null };
export type LoadDiagnosis = { at: number; model: string; failed: boolean; message: string | null; findings: DiagFinding[]; log_tail: string[] };
export type FocusLevel = "soft" | "deep" | "maximum";
export const focusLevelText: Record<FocusLevel, string> = { soft: "Soft", deep: "Deep", maximum: "Maximum" };
export type FocusService = {
  id: number; name: string; display: string; state: "stopping" | "stopped" | "failed"; error: string | null;
  changed_at: number; restored_at: number | null; restore_error: string | null;
};
export type FocusSession = {
  id: number; started_at: number; ended_at: number | null; power_before: string | null; power_set: string | null;
  prio_pid: number | null; prio_before: number | null; closed: FocusClosed[];
  level: FocusLevel; owner_pid: number | null; origin: "app" | "cli"; affinity_pid: number | null; affinity_before: number | null;
  services: FocusService[];
  visual_before: string | null; snapshot: string | null;
};
export type SvcState = "running" | "stopped" | "starting" | "stopping" | "other";
export type ServiceInfo = { name: string; display: string; state: SvcState; kind: number; binary: string | null; can_stop: boolean; pid: number | null };
export type ServiceCandidate = { info: ServiceInfo; protected: string | null; authorized: boolean };
export type ServiceList = { services: ServiceCandidate[]; system_hidden: number };
export type GpuUser = { pid: number; name: string; vram: number; protected: string | null };
export type Measure = { ram_available: number; vram_available: number | null };
export type FocusPreview = {
  apps: AppGroup[]; protected: AppGroup[]; services: number; session: FocusSession | null; test_pids: number[] | null;
  visual_plan: VisualPlanItem[]; not_touched: [string, string][]; elevated: boolean; needs_admin: string[];
};
export type Impact = { before: Assessment; after: Assessment; freed_ram: number; freed_vram: number };
export type FocusView = { preview: FocusPreview; impacts: (Impact | null)[]; engine_pid: number | null };
export type FocusModel = { path: string; params: EstimateParams; hardware: HardwareReport; gpu_index: number | null };
export type FocusTarget = { pid: number; app: string; name: string };
export type FocusReport = {
  session_id: number | null; closed: FocusTarget[]; remaining: FocusTarget[]; refused: [number, string][];
  power: string | null; priority: string | null; log: string[];
  level: FocusLevel; affinity: string | null; services_stopped: string[]; services_refused: [string, string][];
  gpu_users: GpuUser[]; measure_before: Measure | null; measure_after: Measure | null;
  visual: string[]; snapshot: string | null;
};
type Restored = { app: string; exe: string | null; pid: number | null; error: string | null };
export type RestoreReport = {
  session_id: number | null; reopened: Restored[]; services: Restored[];
  power: string | null; priority: string | null; affinity: string | null; log: string[]; warning: string;
  visual: string | null;
};
export type FocusLogEntry = { ts: number; session_id: number | null; message: string };

// ---- Strata (servidor de inferencia externo) ----
export interface StrataInstalled { root: string; version: string; build: string | null }
export interface StrataRunning { name: string; profile?: string; state: string; port: number; url: string; host?: string; config?: string }
export interface StrataInfo {
  installed: StrataInstalled | null; latest: string | null; latest_error: string | null;
  update_available: boolean; running: StrataRunning[]; default_port: number;
}
export interface StrataLaunchOptions {
  model_path?: string | null; model?: string | null; family?: string | null; context?: string | null;
  kv?: string | null; vision?: string | null; mtp?: string | null; thinking?: string | null;
  parallel?: number | null; port?: number | null;
}
export interface StrataPlan {
  ok: boolean; error?: { code: number; message: string } | string;
  plan?: {
    profile: string; flags: string; warnings: string[]; steps: string[]; drafting?: string;
    model?: { title: string; family: string; model: string; model_gb: number; own_files: boolean; folder: string };
    download?: { gb: number; text: string; engine_missing: boolean; parts: { kind: string; label: string; gb: number }[] };
  };
}
export interface StrataDevice {
  index: number; name: string | null; mem_used: number | null; mem_total: number | null; util: number | null;
  temp: number | null; power: number | null; power_limit?: number | null;
  pcie_gen: number | null; pcie_gen_max: number | null; pcie_width: number | null; pcie_width_max: number | null;
}
export interface StrataRecent {
  id: string; time: number; duration_s: number | null; finish: string | null; prompt_tokens: number | null;
  reused: number | null; output_tokens: number | null; prompt_ms: number | null; decode_ms: number | null;
  first_engine_token_s: number | null;
}
export interface StrataTelemetry {
  schema_version: number; source: string; sampled_at: number | null;
  instance: { boot_time: number | null; server: string | null; state?: string };
  model: { id: string | null; loaded: boolean | null; context: number | null };
  work: {
    slots_effective: number | null; active: number | null; queued: number | null;
    slots: { slot: number; state: string; held_tokens: number | null; prompt_tokens: number | null; generated: number | null; tok_s: number | null }[];
    requests: { id: string; state: string; prompt_tokens: number | null; generated: number | null; prompt_read: number | null }[];
  };
  rates: { answer_tok_s: number | null; answer_window_s: number | null; prefill_tok_s: number | null; output_tokens_server_counter?: number | null };
  devices: StrataDevice[];
  ram: { used: number | null; total: number | null };
  recent: StrataRecent[];
  totals: { since?: number; requests?: number; prompt_tokens?: number; output_tokens?: number };
}
export interface StrataScanBuild {
  family: string; model: string; title: string; state: string; can_start: boolean; custom?: boolean;
  files: { role: string; name: string; path: string; bytes: number }[];
  missing: { name: string; bytes: number; role: string; optional: boolean }[]; download_gb: number;
}
export interface StrataScan {
  ok: boolean; files: { name: string; path: string; role: string; arch: string | null; note: string }[];
  builds: StrataScanBuild[]; problems: unknown[];
  use: { family: string; model: string } | null;
}
export interface StrataCatalogRow {
  family: string; family_title: string | null; model: string; display_name: string | null; about: string | null;
  download_gb: number | null; need_vram_gb: number | null; need_ram_gb: number | null; words: string | null;
  experimental: boolean | null; recommended: boolean | null; custom: boolean | null; installed: boolean | null;
  disk_need_gb: number | null; disk_free_gb: number | null;
}
export interface StrataRemovalItem { path: string; bytes: number; dir: boolean }
export interface StrataInstalledModel {
  id: string; name: string; context_tokens: number | null; config: string; own_dir: string | null;
  items: StrataRemovalItem[]; total_bytes: number;
}
export interface StrataAlias { id: string; base_url: string; context_length: number | null; managed: boolean }
export interface StrataCatalog { ok: boolean; rows: StrataCatalogRow[]; ram_gb: number | null; disk_free_gb: number | null; data_dir: string | null; gpus: { name: string; vram_gb: number; usable: boolean }[] }
export const strataApi = {
  catalog: () => invoke<StrataCatalog>("strata_catalog"),
  info: (checkLatest: boolean) => invoke<StrataInfo>("strata_info", { checkLatest }),
  plan: (opts: StrataLaunchOptions) => invoke<StrataPlan>("strata_plan", { opts }),
  start: (opts: StrataLaunchOptions) => invoke<string>("strata_start", { opts }),
  stop: () => invoke<string>("strata_stop"),
  update: () => invoke<string>("strata_update"),
  scan: (path: string) => invoke<StrataScan>("strata_scan", { path }),
  telemetry: (url: string) => invoke<StrataTelemetry>("strata_telemetry", { url }),
  openMonitor: (url: string) => invoke<void>("strata_open_monitor", { url }),
  openChat: (url: string) => invoke<void>("strata_open_chat", { url }),
  installed: () => invoke<StrataInstalledModel[]>("strata_installed"),
  freePort: (avoid: number[]) => invoke<number>("strata_free_port", { avoid }),
  removeInstalled: (id: string, urls: string[]) => invoke<StrataInstalledModel>("strata_remove_installed", { id, urls }),
  scanDirs: (dirs: string[]) => invoke<StrataScan[]>("strata_scan_dirs", { dirs }),
  download: (family: string, model: string) => invoke<string>("strata_download", { family, model }),
  cancelDownload: () => invoke<boolean>("strata_cancel_download"),
  checkHermes: (url: string) => invoke<string>("strata_check_hermes", { url }),
  hermesAliases: () => invoke<StrataAlias[]>("hermes_strata_aliases"),
  hermesPlanAdd: (model: string, port: number, ctx: number) => invoke<HermesPlan>("hermes_strata_plan_add", { model, port, ctx }),
  hermesPlanRemove: (id: string) => invoke<HermesPlan>("hermes_strata_plan_remove", { id }),
};
