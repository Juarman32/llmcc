// Estado global de la app (runas de Svelte 5). Las páginas leen y escriben aquí;
// los efectos que llaman al backend viven en App.svelte.
import { open } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import { applyTheme, loadTheme, type ThemePref } from "./theme";
import { IS_WEB } from "./edition";
import {
  api, chatApi, measuredSplit, logUi, type ProbeRow,
  type HardwareReport, type ModelInfo, type EstimateParams, type Simulation,
  type EngineSnapshot, type CacheType, type Profile, type LibraryEntry, type Preflight,
  type Catalog, type Options, flattenOptions, type RuleFix, type RulesReport, type BenchProgress,
} from "./api";

export type Page = "pc" | "sim" | "engine" | "library" | "discover" | "chat" | "focus" | "diag" | "strata" | "settings";
export type NglMode = "auto" | "all" | "count";

class AppState {
  page = $state<Page>("pc");
  theme = $state<ThemePref>(loadTheme());
  setTheme(t: ThemePref) { this.theme = t; applyTheme(t); }
  #error = $state<string | null>(null);
  /** Error visible; también queda en el registro de LLMCC (Diagnóstico). */
  get error() { return this.#error; }
  set error(v: string | null) {
    if (v && v !== this.#error) logUi("error", v);
    this.#error = v;
  }
  /** Aviso de algo que ha salido bien (se cierra solo). */
  #noticeTimer: ReturnType<typeof setTimeout> | undefined;
  #notice = $state<string | null>(null);
  get notice() { return this.#notice; }
  set notice(v: string | null) {
    if (v) logUi("aviso", v);
    this.#notice = v;
    clearTimeout(this.#noticeTimer);
    if (v) this.#noticeTimer = setTimeout(() => (this.#notice = null), 6000);
  }

  // Mi PC
  hw = $state<HardwareReport | null>(null);
  gpuIndex = $state<number | null>(null);
  scanning = $state(false);

  // Simulador
  modelPath = $state(localStorage.getItem("modelPath") ?? "");
  model = $state<ModelInfo | null>(null);
  loadingModel = $state(false);
  /** Hay un archivo arrastrándose sobre la ventana. */
  dragging = $state(false);
  ctx = $state(8192);
  nglMode = $state<NglMode>("auto");
  nglCount = $state(0);
  ctk = $state<CacheType>("f16");
  ctv = $state<CacheType>("f16");
  flashAttn = $state(true);
  ncmoe = $state(0);
  /** Cargar con mmap (por defecto no: ver docs/MMAP.md). */
  mmap = $state(false);
  batch = $state(2048);
  ubatch = $state(512);
  parallel = $state(1);
  kvOffload = $state(true);
  swaFull = $state(false);
  /** Opciones del configurador avanzado (flag → valor; "" si no lleva). */
  options = $state<Options>({});
  /** Plantilla de tarea aplicada (chat, code…), si la hay. */
  task = $state<string | null>(null);
  /** Modo del Simulador: los controles de siempre o todos los parámetros. */
  simMode = $state<"simple" | "advanced">((localStorage.getItem("simMode") as "simple" | "advanced") ?? "simple");
  setSimMode(m: "simple" | "advanced") { this.simMode = m; localStorage.setItem("simMode", m); }
  /** Catálogo de parámetros del llama-server elegido. */
  catalog = $state<Catalog | null>(null);
  catalogFor = "";
  catalogError = $state<string | null>(null);
  sim = $state<Simulation | null>(null);
  /** Id del modelo abierto en la biblioteca y sus perfiles. */
  modelId = $state<number | null>(null);
  profiles = $state<Profile[]>([]);
  /** Perfil aplicado (se olvida al tocar cualquier parámetro a mano). */
  profileId = $state<number | null>(null);

  // Biblioteca
  library = $state<LibraryEntry[] | null>(null);
  /** Modelo que el Simulador manda a la pestaña Strata. */
  strataModelPath = $state<string | null>(null);
  /** Malla de reglas por ruta de modelo (configuración de la Biblioteca). */
  libraryRules = $state<Record<string, RulesReport>>({});
  libraryBusy = $state(false);
  /** Búsqueda con la que abrir la Biblioteca (p. ej. tras una descarga). */
  libraryQuery = $state("");

  // Motor
  serverPath = $state(localStorage.getItem("serverPath") ?? "");
  port = $state(Number(localStorage.getItem("port")) || 8080);
  engine = $state<EngineSnapshot | null>(null);
  /** Simulación con la que se lanzó el motor (para comparar con lo medido). */
  launchedSim = $state<Simulation | null>(null);
  launchedModel = $state<string | null>(null);
  logs = $state<string[]>([]);
  procVram = $state<number | null>(null);
  /** Comprobaciones previas (procesos en la GPU, otros llama-server, puerto). */
  preflight = $state<Preflight | null>(null);
  busy = $state(false);
  /** Cambia al activar o desactivar la calibración (fuerza recalcular). */
  calRev = $state(0);
  /** El modelo necesita liberar RAM: se pregunta qué hacer antes de lanzarlo. */
  focusPrompt = $state(false);
  /** La malla de reglas encontró errores al pulsar Iniciar. */
  rulesPrompt = $state(false);
  /** Modelo que se está mandando a Hermes (abre el diálogo). */
  /** Cambia al tocar la configuración de Hermes (refresca el panel). */
  hermesRev = $state(0);
  hermesTarget = $state<{ path: string; name: string; params: EstimateParams | null; options: Options | null; profileId: number | null; profileName: string | null } | null>(null);

  params = $derived<EstimateParams>({
    n_ctx: this.ctx,
    gpu_layers: this.nglMode === "count" ? { mode: "count", value: this.nglCount } : { mode: this.nglMode },
    cache_type_k: this.ctk, cache_type_v: this.ctv, n_batch: this.batch, n_ubatch: this.ubatch, flash_attn: this.flashAttn,
    n_parallel: this.parallel, n_cpu_moe: this.ncmoe, swa_full: this.swaFull, kv_offload: this.kvOffload, mmap: this.mmap,
  });

  /** Carga el catálogo del llama-server elegido (una vez por ruta). */
  async loadCatalog(force = false) {
    const s = this.serverPath.trim();
    if (!s || (!force && s === this.catalogFor)) return;
    this.catalogFor = s;
    this.catalogError = null;
    try { const c = await api.paramCatalog(s); if (this.catalogFor === s) this.catalog = c; }
    catch (e) { if (this.catalogFor === s) { this.catalog = null; this.catalogError = String(e); } }
  }

  setOption(flag: string, value: string | null, remove: string[] = []) {
    const o = { ...this.options };
    for (const r of remove) delete o[r];
    if (value == null) delete o[flag]; else o[flag] = value;
    this.options = o;
  }

  running = $derived(this.engine != null && ["starting", "loading", "ready"].includes(this.engine.state.state));
  measured = $derived(this.engine ? measuredSplit(this.engine) : null);

  /** La GPU que usa el estimador si el usuario no elige: la dedicada con más VRAM. */
  defaultGpu(): number | null {
    const g = this.hw?.gpus ?? [];
    let best: number | null = null;
    g.forEach((x, i) => {
      if (best == null) { best = i; return; }
      const b = g[best];
      if ((!x.integrated && b.integrated) || (x.integrated === b.integrated && x.dedicated_vram > b.dedicated_vram)) best = i;
    });
    return best;
  }

  fail(e: unknown) { this.error = String(e); this.errorDiag = false; }
  /** El último error tiene diagnóstico (falló al lanzar un modelo). */
  errorDiag = $state(false);

  /** «Medir de verdad»: paso en curso, o null. */
  measuring = $state<string | null>(null);
  /** Resultado de la última medida rápida (velocidad). */
  measuredBench = $state<{ path: string; prompt: number | null; gen: number | null } | null>(null);
  /** Avance en vivo de la prueba de velocidad de «Medir de verdad». */
  liveBench = $state<(BenchProgress & { path: string; done: boolean }) | null>(null);
  /** Medir en silencio la primera ejecución de cada modelo. */
  silentMeasure = $state(localStorage.getItem("silentMeasure") === "1");
  setSilentMeasure(on: boolean) { this.silentMeasure = on; localStorage.setItem("silentMeasure", on ? "1" : "0"); }

  private async waitReady(timeoutMs: number): Promise<boolean> {
    const t0 = Date.now();
    while (Date.now() - t0 < timeoutMs) {
      const s = await api.engineStatus().catch(() => null);
      this.engine = s;
      if (s?.state.state === "ready") return true;
      if (!s || s.state.state === "exited") return false;
      await new Promise((r) => setTimeout(r, 700));
    }
    return false;
  }

  /** Carga el modelo con los parámetros elegidos, prueba la velocidad con un
   *  prompt corto, mide la memoria real por componente y lo descarga (≈30 s). */
  async measure() {
    if (!this.sim || !this.model || this.measuring) return;
    if (!this.serverPath) { this.error = "Elige primero la ruta de llama-server."; return; }
    const cur = await api.engineStatus().catch(() => null);
    if (cur && cur.state.state !== "exited") { this.error = "Hay un modelo en marcha: detenlo antes de medir."; return; }
    if (this.sim.rules?.errors) {
      this.error = "La malla de reglas marca errores en esta configuración: corrígelos antes de medir.";
      return;
    }
    const path = this.modelPath;
    this.liveBench = null;
    this.measuring = "Cargando el modelo…";
    this.error = null;
    try {
      this.launchedSim = this.sim;
      this.launchedModel = this.model.name ?? this.model.architecture;
      this.engine = await api.startEngine(this.serverPath, path, this.params, this.sim.estimate.gpu_layers, this.port,
        null, this.sim.estimate, this.options);
      if (!(await this.waitReady(300_000))) {
        this.error = "El modelo no llegó a cargar: mira Diagnóstico.";
        this.errorDiag = true;
        return;
      }
      this.measuring = "Probando la velocidad…";
      this.liveBench = { path, phase: "prompt", tokens: 0, total: 0, tps: null, done: false };
      const off = await listen<BenchProgress>("bench-progress", (ev) => {
        if (this.liveBench?.path === path) this.liveBench = { ...ev.payload, path, done: false };
      });
      const b = await api.engineBench().catch(() => null).finally(off);
      if (this.liveBench?.path === path) {
        if (b) this.liveBench = { ...this.liveBench, phase: "gen", tps: b.gen_tps, done: true };
        else this.liveBench = null;
      }
      this.measuredBench = { path, prompt: b?.prompt_tps ?? null, gen: b?.gen_tps ?? null };
      // El registro de la ejecución se actualiza cada 2 s con la VRAM real.
      this.measuring = "Midiendo la memoria…";
      await new Promise((r) => setTimeout(r, 4500));
      this.measuring = "Descargando…";
      await api.stopEngine();
      await new Promise((r) => setTimeout(r, 1200));
    } catch (e) {
      this.fail(e);
      await api.stopEngine().catch(() => {});
    } finally {
      this.measuring = null;
      this.measureTick++;
    }
  }
  /** Cambia al terminar una medida (para refrescar el panel). */
  measureTick = $state(0);

  /** Medida silenciosa: en la primera ejecución de un modelo sin medidas, una
   *  prueba de velocidad corta en cuanto está listo. */
  private async silentFirstRun() {
    if (await this.waitReady(300_000)) await api.engineBench().catch(() => null);
  }

  async loadHardware() {
    this.scanning = true;
    try {
      this.hw = await api.hardware();
      if (this.gpuIndex == null || this.gpuIndex >= this.hw.gpus.length) this.gpuIndex = this.defaultGpu();
    } catch (e) { this.fail(e); }
    this.scanning = false;
  }

  async pickModel() {
    const p = await open({ multiple: false, filters: [{ name: "Modelos GGUF", extensions: ["gguf"] }] });
    if (typeof p === "string") await this.loadModel(p);
  }

  async loadModel(path = this.modelPath, quiet = false) {
    path = path.trim().replace(/^"|"$/g, "");
    if (!path) return;
    this.modelPath = path;
    this.error = null;
    this.loadingModel = true;
    try {
      const m = await api.inspectModel(path);
      // Las opciones avanzadas y la plantilla son de cada modelo (p. ej. --mmproj).
      if (path !== this.model?.files[0]) { this.options = {}; this.task = null; }
      this.model = m;
      this.profileId = null;
      localStorage.setItem("modelPath", path);
      // Registrar en la biblioteca para poder guardar perfiles (si falla, el
      // Simulador sigue funcionando sin ellos).
      this.modelId = null; this.profiles = [];
      api.libraryRegister(path).then(async (id) => {
        if (path !== this.modelPath) return;
        this.modelId = id;
        this.profiles = await api.profiles(id);
      }).catch(() => {});
      if (m.context_length) this.ctx = Math.min(this.ctx, m.context_length);
      this.nglCount = m.n_layer + 1;
      if (!m.expert_count) this.ncmoe = 0;
    } catch (e) {
      this.model = null; this.sim = null;
      // Al arrancar, el último modelo puede haberse borrado: se olvida sin avisar.
      if (quiet) { this.modelPath = ""; localStorage.removeItem("modelPath"); } else this.fail(e);
    }
    this.loadingModel = false;
  }

  /** Aplica unos parámetros guardados a los controles del Simulador. */
  applyParams(p: EstimateParams, port?: number) {
    this.ctx = p.n_ctx || (this.model?.context_length ?? 8192);
    this.nglMode = p.gpu_layers.mode;
    if (p.gpu_layers.mode === "count") this.nglCount = p.gpu_layers.value;
    this.ctk = p.cache_type_k; this.ctv = p.cache_type_v;
    this.flashAttn = p.flash_attn;
    this.ncmoe = p.n_cpu_moe;
    this.mmap = p.mmap ?? false;
    this.batch = p.n_batch || 2048;
    this.ubatch = p.n_ubatch || 512;
    this.parallel = p.n_parallel || 1;
    this.kvOffload = p.kv_offload ?? true;
    this.swaFull = p.swa_full ?? false;
    if (port) this.port = port;
  }

  applyProfile(p: Profile) {
    this.applyParams(p.params, p.port);
    this.options = flattenOptions(p.options);
    this.task = p.task;
    this.profileId = p.id;
  }

  async saveProfile(name: string) {
    if (this.modelId == null) return;
    try {
      this.profiles = await api.saveProfile(this.modelId, name, this.params, this.port, this.options, this.task,
        this.serverPath || null);
      this.profileId = this.profiles.find((p) => p.name === name.trim())?.id ?? null;
    } catch (e) { this.fail(e); }
  }

  async deleteProfile(id: number) {
    try {
      await api.deleteProfile(id);
      this.profiles = this.profiles.filter((p) => p.id !== id);
      if (this.profileId === id) this.profileId = null;
    } catch (e) { this.fail(e); }
  }

  /** Abre «Enviar a Hermes» con lo que hay en el Simulador. */
  sendSimToHermes() {
    if (!this.model || !this.modelPath) return;
    const prof = this.profileDirty() ? null : this.profiles.find((x) => x.id === this.profileId) ?? null;
    this.hermesTarget = {
      path: this.modelPath, name: this.model.name ?? this.modelPath.split(/[\\/]/).pop() ?? "",
      params: { ...this.params }, options: { ...this.options }, profileId: null, profileName: prof?.name ?? null,
    };
  }

  /** ¿Los controles coinciden todavía con el perfil aplicado? */
  profileDirty(): boolean {
    const p = this.profiles.find((x) => x.id === this.profileId);
    return !p || !sameParams(p.params, this.params) || p.port !== this.port
      || !sameParams(flattenOptions(p.options) as never, this.options as never);
  }

  async loadLibrary() {
    if (!this.hw) return;
    this.libraryBusy = true;
    try { this.library = await api.libraryEntries(this.hw, this.gpuIndex); } catch (e) { this.fail(e); }
    this.libraryBusy = false;
    // La malla lee cada GGUF: va aparte para no retrasar la lista.
    api.libraryRules(this.hw, this.gpuIndex, this.serverPath || null)
      .then((r) => (this.libraryRules = r)).catch(() => {});
  }

  async scanLibrary() {
    this.libraryBusy = true;
    try {
      const r = await api.libraryScan();
      if (r.errors.length) this.error = `Escaneo: ${r.found} modelos. No se pudieron leer:\n` + r.errors.map(([p, e]) => `${p}: ${e}`).join("\n");
      await this.loadLibrary();
      return r;
    } catch (e) { this.fail(e); }
    finally { this.libraryBusy = false; }
  }

  /** Abre un modelo de la biblioteca en el Simulador, con un perfil si se da. */
  async openInSim(path: string, profile?: Profile) {
    if (!this.stayOnPage) this.page = "sim";
    await this.loadModel(path);
    if (profile && this.model) this.applyProfile(profile);
  }

  /** Carga el modelo con el perfil y lo arranca sin pasar por los controles. */
  async startWith(path: string, profile: Profile | null, stay = false) {
    this.stayOnPage = stay;
    try { await this.startWithInner(path, profile); } finally { this.stayOnPage = false; }
  }

  /** Resultado de la prueba de tool calling por ruta de modelo. */
  probes = $state<Record<string, ProbeRow>>({});
  async loadProbes() {
    try { this.probes = Object.fromEntries((await chatApi.probes()).map((p) => [p.model_path, p])); } catch { /* sin datos */ }
  }

  /** Mientras se arranca desde otra página (el Chat), no se cambia de página. */
  private stayOnPage = false;

  private async startWithInner(path: string, profile: Profile | null) {
    await this.openInSim(path, profile ?? undefined);
    if (!this.model || !this.hw) return;
    try {
      this.sim = await api.simulate(this.modelPath, this.params, this.hw, this.gpuIndex, this.serverPath || null, this.port, this.options);
    } catch (e) { this.fail(e); return; }
    if (this.sim.assessment.verdict === "not_recommended") {
      this.error = "Este perfil no es recomendable en este equipo: revisa los parámetros en el Simulador.";
      return;
    }
    if (!this.serverPath) { this.error = "Elige primero la ruta de llama-server."; return; }
    await this.start();
  }

  /** Muestra los escenarios del Simulador (alternativas que caben). */
  showAlternatives() {
    this.focusPrompt = false;
    this.page = "sim";
    setTimeout(() => document.getElementById("scenarios")?.scrollIntoView({ behavior: "smooth", block: "start" }), 200);
  }

  /** Buscando llama-server por todos los discos. */
  scanningServers = $state(false);

  /** Elige un llama-server si no hay ninguno: el guardado, el del PATH, el
   *  más nuevo de los sitios habituales y, la primera vez, buscando en todo el PC. */
  async autoFindServer() {
    if (this.serverPath) return;
    let p = await api.savedServerPath().catch(() => null) ?? await api.findServer().catch(() => null);
    if (!p) p = (await api.enginesDetect().catch(() => []))[0]?.path ?? null;
    if (!p && !localStorage.getItem("serverScanDone")) {
      p = (await this.scanServers(true))[0]?.path ?? null;
    }
    if (p && !this.serverPath) this.serverPath = p;
  }

  /** Busca llama-server en todos los discos (hasta ~45 s). */
  async scanServers(quiet = false) {
    this.scanningServers = true;
    try {
      const r = await api.enginesScan();
      localStorage.setItem("serverScanDone", "1");
      if (!quiet) this.notice = r.length ? `Encontrados ${r.length} llama-server.` : "No hay ningún llama-server en este PC: descárgalo en Motor.";
      if (r.length && !this.serverPath) this.serverPath = r[0].path;
      return r;
    } catch (e) { if (!quiet) this.fail(e); return []; }
    finally { this.scanningServers = false; }
  }

  async pickServer() {
    const p = await open({ multiple: false, filters: [{ name: "llama-server", extensions: ["exe", ""] }] });
    if (typeof p === "string") this.serverPath = p;
  }

  /** Lanza el modelo. Si necesita liberar RAM, primero pregunta (Focus,
   *  alternativas o iniciar igualmente): la decisión es siempre del usuario. */
  /** Aplica las correcciones de la malla de reglas a los controles. */
  async applyFixes(fixes: RuleFix[]) {
    if (!fixes.length) return;
    try {
      const r = await api.rulesApply(this.params, this.options, fixes);
      this.applyParams(r.params, this.port);
      this.options = r.options;
      this.notice = `Correcciones aplicadas (${fixes.length}).`;
    } catch (e) { this.fail(e); }
  }

  async start(force = false, acceptRules = false) {
    if (!this.sim || !this.model) return;
    if (this.sim.issues?.some((i) => i.level === "error")) {
      this.error = "Revisa la configuración: " + this.sim.issues.filter((i) => i.level === "error").map((i) => i.message).join(" · ");
      return;
    }
    // En LLMCC Server no hay Focus (es de Windows): se carga sin preguntar.
    if (!force && !IS_WEB && this.sim.assessment.verdict === "needs_focus") { this.focusPrompt = true; return; }
    this.focusPrompt = false;
    // Con un error de la malla de reglas no se lanza sin confirmación.
    if (!acceptRules && this.sim.rules?.errors) { this.rulesPrompt = true; return; }
    this.rulesPrompt = false;
    this.busy = true; this.error = null;
    try {
      localStorage.setItem("serverPath", this.serverPath);
      localStorage.setItem("port", String(this.port));
      this.launchedSim = this.sim;
      this.launchedModel = this.model.name ?? this.model.architecture;
      this.logs = [];
      this.procVram = null;
      const profileId = this.profileDirty() ? null : this.profileId;
      const path = this.modelPath;
      const silent = this.silentMeasure ? await api.lastRunError(path).catch(() => null) : null;
      this.engine = await api.startEngine(this.serverPath, path, this.params, this.sim.estimate.gpu_layers, this.port,
        profileId, this.sim.estimate, this.options, acceptRules);
      if (!this.stayOnPage) this.page = "engine";
      if (this.silentMeasure && (!silent || silent.error.incomplete)) void this.silentFirstRun();
    } catch (e) { this.fail(e); this.errorDiag = true; }
    this.busy = false;
  }

  async stop() {
    this.busy = true;
    try { await api.stopEngine(); } catch (e) { this.fail(e); }
    this.busy = false;
  }
}

export const app = new AppState();

/** Igualdad de parámetros sin depender del orden de las claves. */
export function sameParams(a: EstimateParams, b: EstimateParams): boolean {
  const norm = (x: unknown): unknown =>
    x && typeof x === "object" ? Object.fromEntries(Object.entries(x).sort(([k1], [k2]) => k1.localeCompare(k2)).map(([k, v]) => [k, norm(v)])) : x;
  return JSON.stringify(norm(a)) === JSON.stringify(norm(b));
}

export const stateText: Record<string, string> = {
  starting: "Arrancando", loading: "Cargando modelo", ready: "Listo", stopping: "Deteniendo", exited: "Detenido",
};

/** Clase del punto de estado: distingue la parada pedida de una caída. */
export function dotClass(s: EngineSnapshot["state"]): string {
  if (s.state === "exited") return s.requested ? "exited" : "crashed";
  return s.state;
}
export function stateLabel(s: EngineSnapshot["state"]): string {
  if (s.state === "exited" && !s.requested) return `Terminó inesperadamente (código ${s.code ?? "?"})`;
  return stateText[s.state];
}
