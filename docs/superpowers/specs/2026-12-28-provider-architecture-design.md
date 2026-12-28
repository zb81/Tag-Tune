# 能力驱动的查询来源架构设计

日期：2026-12-28
状态：待确认
适用项目：Tag Tune

## 1. 背景与意图

Tag Tune 目前有三类外部数据来源：

- MusicBrainz：歌曲信息查询 + Cover Art Archive 封面
- 网易云音乐：歌曲信息查询、歌词查询、AppID/PrivateKey 与扫码登录会话
- LRCLIB：歌词查询

以后还会增加其他查询来源，可能同时包含公开 HTTP 接口和需要账号登录的接口。

本设计的目标是把“查询来源”从 `app.rs` 中分散的条件分支，整理成**能力驱动的 Provider 架构**：每个来源通过描述信息声明自己的能力，通过统一接口提供歌曲信息查询、歌词查询和可选认证；UI 根据注册表的描述自动生成来源切换、标题/描述、登录状态和结果弹窗。

方案选择过程：

- 方案 A：只统一数据模型和错误，保留大部分 UI 分支。改动小，但以后增加来源仍需改 UI。
- **方案 B（已选择）**：能力驱动 Provider 架构，统一模型、注册表、能力描述、认证抽象和通用 UI 组件。
- 方案 C：外部动态插件/WASM/脚本。能力最强但复杂度和安全成本过高，不采用。

## 2. 目标

1. 新增一个仅提供歌曲信息或歌词的来源时，**主要工作收敛为新增一个 provider 适配模块 + 在注册表注册 + 补充来源文案**。
2. 来源的排序、默认来源、显示名称、徽标、是否支持分页、是否需要登录等由 `SourceDescriptor` 统一描述，不再散落在 UI 中。
3. 歌曲信息候选项和歌词候选项使用统一模型，不再让网易云歌词转换成 `lrclib::LyricCandidate`。
4. 网易云登录状态、扫码登录、登录失效处理抽成认证能力，歌曲查询栏和歌词查询栏复用同一个登录状态组件与认证流程。
5. 设置中来源使用稳定字符串 ID，兼容现有 `musicbrainz` / `netease` / `lrclib` 配置。
6. 保持现有界面布局、交互行为、测试中的元素 ID 和调试构建栈安全约束。

## 3. 非目标

- 不实现新的查询来源（QQ 音乐、Genius 等）。
- 不做动态插件加载或运行时脚本系统。
- 不重做界面视觉风格，只做组件通用化。
- 不改变网络库和后台执行模型：仍使用 `ureq`，仍在 `cx.background_executor()` 中执行阻塞请求。
- 不一次性引入异步 trait 框架或 tokio 运行时。

## 4. 现状与约束

现有结构：

- `src/musicbrainz.rs`、`src/netease.rs`、`src/lrclib.rs`：网络请求与响应解析。
- `src/app.rs`：来源枚举分支、候选弹窗、歌词弹窗、登录 UI、来源切换按钮、分页和结果解析调度。
- `src/settings.rs`：`LookupSource` 和 `LyricsSource` 枚举。
- `src/i18n.rs`：来源标题、描述、结果和错误文案。
- 测试通过 `gpui_kit` 的 headless 窗口运行，无真实网络请求；调试构建下渲染函数需保持较小栈帧（继续使用拆分函数 + `#[inline(never)]`）。

约束：

- 保留 Rust 2024 单二进制结构，不新增重量级依赖。
- 保持现有 UI 的稳定元素 ID，如 `lookup-source-musicbrainz`、`lookup-source-netease`、`lyrics-source-lrclib`、`lyrics-source-netease`、`candidates-*`、`lyric-*`，便于现有 UI 测试和后续自动化。
- 设置文件旧值必须继续可读；未知来源 ID 不能导致整个设置加载失败。
- Provider 返回的错误不能泄露 access token、签名或完整签名 URL。
- Provider 网络调用阻塞式执行；传给后台任务的类型必须 `Send + Sync + 'static`。

## 5. 总体架构

新增 `src/sources/` 模块，现有协议模块保留为底层客户端，新模块作为适配层接入统一接口：

```text
src/
  sources/
    mod.rs          # 对外导出与注册入口
    model.rs        # SourceId、SourceDescriptor、查询条件、统一候选/结果模型
    error.rs        # SourceError 统一错误
    registry.rs     # SourceRegistry：来源注册、排序、能力查询
    musicbrainz.rs  # MusicBrainz adapter（MetadataProvider）
    netease.rs      # 网易云 adapter（MetadataProvider + LyricProvider + AuthProvider）
    lrclib.rs       # LRCLIB adapter（LyricProvider）
  auth/
    mod.rs          # AuthStatus、AuthAction、AuthService trait
    netease.rs      # 从 app.rs 抽出的网易云账号状态与扫码登录控制器
  musicbrainz.rs    # 保留协议与解析客户端
  netease.rs        # 保留协议、签名、解析客户端
  lrclib.rs         # 保留协议、解析客户端
  app.rs            # 只依赖统一模型、注册表和通用 UI 组件
```

### 5.1 来源标识与描述

`SourceId` 是稳定的小写字符串标识，序列化为普通字符串：

- `"musicbrainz"`
- `"netease"`
- `"lrclib"`

`Settings` 中继续使用字段名 `lookup_source` / `lyrics_source`，值改为 `SourceId`。旧的枚举序列化值正好也是这些字符串，因此旧配置可直接读取；之后由 `SourceRegistry` 校验，未知来源在应用时回退到该用途的默认来源并记录日志，而不是让 `Settings::load_from` 整体失败。

```rust
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceIcon {
    Badge(&'static str), // 例如 "MB"、"NE"、"LRC"
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceCapabilities {
    pub metadata: bool,
    pub lyrics: bool,
    pub metadata_paging: bool,
    pub metadata_thumbnails: bool,
    pub metadata_resolution: bool,
    pub lyrics_download: bool,
}

#[derive(Clone, Debug)]
pub struct SourceDescriptor {
    pub id: SourceId,
    pub icon: SourceIcon,
    pub order: u16,
    pub capabilities: SourceCapabilities,
    /// 是否展示账号/登录状态区；具体登录实现由 AuthService 提供。
    pub auth: Option<AuthKind>,
}
```

`AuthKind` 目前仅支持 `QrLogin`（网易云），后续可扩展 `TokenInput`、`OAuth` 等；UI 不直接匹配具体来源。

来源文案通过 `Texts` 的新方法按 `SourceId` 查询，例如：

- `source_name(&SourceId)`（查询栏按钮文字，如“网易云”）
- `source_badge` 由 `SourceDescriptor` 提供
- `metadata_source_title(&SourceId)` / `metadata_source_hint(&SourceId)`
- `lyrics_source_title(&SourceId)` / `lyrics_source_hint(&SourceId)`

未注册来源回退到通用文案。现有英/简/繁三语文案由 `Texts` 统一处理，繁体继续通过 OpenCC 转换。

### 5.2 统一结果模型

```rust
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookupOutcome {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub year: String,
    pub genre: String,
    pub track: String,
    pub disc: String,
    pub cover: Option<CoverArt>,
    pub cover_error: Option<String>,
    pub score: u32,
}

#[derive(Clone)]
pub struct MetadataCandidate {
    pub source: SourceId,
    pub outcome: LookupOutcome,
    /// Provider 私有数据（如 MusicBrainz release id、网易云 songId、封面 URL）。
    /// 仅由声明该 source 的 Provider 解析；UI 不读取其内容。
    pub payload: Arc<dyn Any + Send + Sync>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LyricCandidate {
    pub source: SourceId,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<f64>,
    pub instrumental: bool,
    pub plain_lyrics: Option<String>,
    pub synced_lyrics: Option<String>,
}
```

`LyricCandidate::lyrics()`、`has_synced_lyrics()`、`has_lyrics()` 保留现有逻辑。歌词候选来源写入 `source`，歌词弹窗不再通过转换函数伪造 `lrclib::LyricCandidate`。

### 5.3 Provider 接口

使用同步阻塞接口，因为网络调用在后台执行器中运行；不在 trait 中使用 async 函数。

```rust
pub struct MetadataQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
}

pub struct PageRequest {
    pub page: usize,
    pub page_size: usize,
}

pub struct MetadataSearchPage {
    pub candidates: Vec<MetadataCandidate>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
}

pub struct LyricQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
}

pub trait MetadataProvider: Send + Sync {
    fn descriptor(&self) -> &SourceDescriptor;

    /// 本地校验查询参数、配置/登录状态是否满足；返回 SourceError。
    fn validate(&self, ctx: &ProviderContext, query: &MetadataQuery) -> Result<(), SourceError>;

    fn search(
        &self,
        ctx: &ProviderContext,
        query: &MetadataQuery,
        page: &PageRequest,
    ) -> Result<MetadataSearchPage, SourceError>;

    fn thumbnail(
        &self,
        ctx: &ProviderContext,
        candidate: &MetadataCandidate,
    ) -> Option<Vec<u8>>;

    fn resolve(
        &self,
        ctx: &ProviderContext,
        candidate: &MetadataCandidate,
    ) -> Result<LookupOutcome, SourceError>;
}

pub trait LyricProvider: Send + Sync {
    fn descriptor(&self) -> &SourceDescriptor;

    fn validate(&self, ctx: &ProviderContext, query: &LyricQuery) -> Result<(), SourceError>;

    fn search(
        &self,
        ctx: &ProviderContext,
        query: &LyricQuery,
    ) -> Result<Vec<LyricCandidate>, SourceError>;
}

```

`ProviderContext` 是传给 Provider 的数据集合，包含：

- `Settings` 中与查询相关的只读配置（如 NetEase AppID/PrivateKey、语言）
- `AuthSnapshot`：由应用层 `AuthManager` 提供的纯数据会话快照（是否配置凭证、用户 token、设备 ID 等）
- 公共 HTTP User-Agent / 超时配置

具体实现中，后台任务只需要克隆所需字段（例如网易云凭据、设备 ID、access token）发送到后台线程，不要把 `App` 或 `Window` 传进 Provider。Provider 不直接读文件或解析 `netease-session.json`，会话持久化统一由 `AuthManager` 负责。

### 5.4 注册表

```rust
pub struct SourceEntry {
    pub descriptor: SourceDescriptor,
    pub metadata: Option<Arc<dyn MetadataProvider>>,
    pub lyrics: Option<Arc<dyn LyricProvider>>,
    pub auth: Option<Arc<dyn AuthProvider>>,
}

pub struct SourceRegistry {
    entries: Vec<SourceEntry>,
}

impl SourceRegistry {
    pub fn builtin() -> Self;
    pub fn metadata_sources(&self) -> impl Iterator<Item = &SourceDescriptor>;
    pub fn lyric_sources(&self) -> impl Iterator<Item = &SourceDescriptor>;
    pub fn metadata(&self, id: &SourceId) -> Option<&dyn MetadataProvider>;
    pub fn lyrics(&self, id: &SourceId) -> Option<&dyn LyricProvider>;
    pub fn auth(&self, id: &SourceId) -> Option<&dyn AuthProvider>;
    pub fn default_metadata(&self) -> SourceId; // MusicBrainz
    pub fn default_lyrics(&self) -> SourceId;   // LRCLIB
    pub fn contains(&self, id: &SourceId) -> bool;
}
```

初始顺序由 `order` 决定：

- 歌曲信息：MusicBrainz → 网易云
- 歌词：LRCLIB → 网易云（保持当前 UI 顺序和默认值）

增加来源只需：

1. 在 `src/sources/<source>.rs` 实现所需 trait；
2. 在 `SourceRegistry::builtin()` 加入一条 `SourceEntry`；
3. 在 i18n 补充来源名称与描述（若缺失则有通用回退）。

## 6. 认证抽象

将网易云账号逻辑从 `app.rs` 抽到 `auth/`，由**应用级 `AuthManager`** 统一持有认证状态和登录任务生命周期，Provider 只消费纯数据快照。

### 6.1 所有权与任务生命周期（设计决定）

- `app.rs` 持有唯一的 `AuthManager`。每个需要认证的来源对应一个 `AuthDriver` 实现（初期只有 `NeteaseAuthDriver`，位于 `auth/netease.rs`）。
- `AuthDriver` 负责纯逻辑与网络步骤：
  - 根据配置/会话快照计算语义状态
  - 生成登录二维码/挑战
  - 轮询登录状态并返回结果
  - 处理会话有效期、清理 token、持久化结构转换
- `AuthManager` 负责：
  - 保存各来源的会话状态与打开中的登录弹窗状态
  - 在 GPUI 后台执行器上启动/取消扫码和轮询任务
  - 维护每个来源独立的任务代次（`seq`），旧任务结果一律丢弃
  - 调用持久化接口写入 `netease-session.json`
- 歌曲查询栏、歌词查询栏和设置弹窗只读取 `AuthManager::status(source_id)` 并发送 `AuthCommand`（登录/重新登录/退出）。三方看到的状态始终一致。
- Provider 的 `ProviderContext` 只带 `AuthSnapshot`（是否配置、access token/设备 ID 等），不负责打开登录弹窗或写会话文件。

### 6.2 语义状态与本地化（设计决定）

认证状态只返回语义数据，不返回预先格式化的界面文本；界面文案由 `Texts` 按当前语言动态生成，因此切换语言会立即更新已打开的登录状态/弹窗。

```rust
pub enum AuthStatus {
    NotRequired,
    MissingConfig,
    NeedsLogin,
    Ready,
    /// 认证/登录流程失败；detail 仅保存安全诊断信息。
    Failed { kind: SourceErrorKind },
}

pub enum AuthCommand {
    BeginLogin,
    PollLogin,
    Logout,
    CancelLogin,
}
```

`AuthManager` 对外暴露类似：

```rust
impl AuthManager {
    pub fn status(&self, source: &SourceId, ctx: &ProviderContext) -> AuthStatus;
    pub fn snapshot(&self, source: &SourceId) -> Option<AuthSnapshot>;
    /// 开始扫码登录；由 app 在后台执行器中推进后续 poll 任务。
    pub fn begin_login(&mut self, source: &SourceId, window: &mut Window, cx: &mut Context<TagTuneApp>);
    pub fn logout(&mut self, source: &SourceId, cx: &mut Context<TagTuneApp>);
    pub fn cancel_login(&mut self, source: &SourceId, cx: &mut Context<TagTuneApp>);
}
```

### 6.3 通用 UI

- 提取通用 `render_auth_controls(source_id, status, command_sink)`：状态圆点 + 本地化状态文字 + 登录/重新登录/退出按钮。
- 歌曲查询栏和歌词查询栏都调用同一个组件；只有当前选中来源声明了 `auth` 时展示。
- 二维码弹窗保留为通用登录弹窗，由 `AuthManager` 的登录状态驱动；当前仍只有网易云 `QrLogin` 一种实现。
- 按钮 ID 保持兼容：歌曲查询栏继续生成 `netease-login`，歌词栏继续生成 `lyrics-netease-login`（由调用方可选前缀决定）。

### 6.4 认证错误处理规则（设计决定）

统一下列规则，所有来源/用途共用同一编排路径：

1. **前置校验是硬性门槛**：开始查询前先校验查询参数与认证状态。
   - 未配置凭证：状态栏显示 `MissingConfig` 本地化错误，不发起网络请求，也不自动弹二维码。
   - 有凭证但无有效用户会话：状态栏显示需要登录，自动打开二维码登录弹窗。
2. **查询过程中返回 `LoginRequired`**（扫码过期、token 失效、服务端 301 等）：
   - 通过 `AuthManager` 清除该来源用户 token 并持久化；
   - 状态栏显示需要登录，自动打开二维码登录弹窗；
   - 丢弃本次查询结果。
3. **返回 `NotAuthorized`**（应用无接口权限）：只显示本地化错误，保留当前会话，不自动打开登录弹窗。
4. Provider 的 `validate` 和 `search` 只返回语义 `SourceErrorKind`；上述“清 token / 打开登录”的副作用统一由应用编排层根据错误类别触发，避免每个 Provider 重复实现。
5. 手动点击扫码登录时若凭证缺失/格式错误，仍打开登录弹窗并显示对应失败状态，与现有行为一致。

### 6.5 文案与错误详情规则（设计决定）

- `AuthStatus` 不携带界面文本；UI 根据来源名称和状态枚举调用 `Texts` 生成本地化文案。
- `SourceError.detail` 仅允许用于诊断/补充的安全细节（例如 HTTP 状态、服务端返回的非敏感业务消息），不得包含 token、签名、完整签名 URL、cookie、私钥或本地敏感路径。
- UI 默认按 `SourceErrorKind` 使用本地化模板；只有已确认安全的 detail 才附加显示。各 Provider 的错误映射单元测试需断言敏感字段不会进入 `SourceError.detail`。

## 7. UI 通用化

### 7.1 通用来源选择栏

新增通用的来源栏构建逻辑（可以仍在 `app.rs` 中拆成独立小函数，避免栈帧过大）：

- 输入：用途（Metadata / Lyrics）、当前选中的 `SourceId`、`SourceRegistry` 中该用途的已排序描述列表。
- 输出：标题、完整描述文本、来源切换按钮、可选认证控件、搜索按钮。
- 使用 `SourceDescriptor.icon` 显示 `MB` / `NE` / `LRC` 徽标。
- 来源按钮 ID：`{prefix}-source-{id}`，其中 prefix 为 `lookup` / `lyrics`，与现有 ID 一致。
- 搜索按钮 ID 保持 `lookup-search` / `lyrics-search`。
- 来源切换时更新设置并持久化；有查询任务进行中时禁用切换，保持现有行为。

### 7.2 歌曲信息查询流程

`app.rs` 不再保留 `CandidateItem::{MusicBrainz, Netease}` 和 `FetchedPage::{MusicBrainz, Netease}`：

- 当前元数据来源：`SourceId`
- 候选列表：`Vec<MetadataCandidate>`
- 分页查询：通过 `ctx.registry.metadata(&source)` 调用 `search`，结果统一转换为 `MetadataSearchPage`
- 候选项解析：通过 `registry.metadata(&candidate.source)` 调用 `resolve` 和 `thumbnail`
- 元数据转换（OpenCC 根据界面语言）仍在统一结果进入 UI 前处理 `LookupOutcome`
- 分页、错误展示、候选解析中的加载状态全部保持现有交互

### 7.3 歌词查询流程

- 当前歌词来源：`SourceId`
- 歌词来源默认 LRCLIB，排在前面
- 搜索：通过 `registry.lyrics(&source)` 调用 `search`
- 弹窗：使用统一 `LyricCandidate`；预览、下载、专辑/时长匹配排序、匹配高亮全部基于统一模型
- 下载路径逻辑不变：保存为音频同目录 `<音频文件名>.lrc`；仅允许来源返回的歌词文本
- 不再存在 LRCLIB → 网易云的自动回退；每个来源独立失败

### 7.4 渲染函数与栈安全

`app.rs` 中继续把大型区域拆成 `#[inline(never)]` 的小函数（来源栏、歌词栏、表单、候选项弹窗、歌词弹窗等）。通用组件函数不要重新合并进 `render_editor` 的大型表达式链，以免调试构建 Windows 主线程栈溢出。所有循环中创建的 `Label` 必须继续使用唯一 `.id(...)`，避免 GPUI 调试构建的重复 a11y 节点 panic。

## 8. 错误模型与 i18n

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceError {
    pub source: SourceId,
    pub kind: SourceErrorKind,
    pub detail: String,
}

pub enum SourceErrorKind {
    MissingConfig,
    LoginRequired,
    NotAuthorized,
    RateLimited,
    Http(u16),
    Network,
    InvalidResponse,
    NoMatch,
    InvalidQuery,
    InvalidCandidate,
    Other,
}
```

- Provider 将底层错误映射为 `SourceErrorKind`，不在 `app.rs` 写来源专用错误匹配。
- `Texts::source_error(&SourceError)` 根据 `kind` 和来源显示名称生成英/简/繁三语提示；保留关键细节（HTTP 状态、限流、配置缺失）且不包含 token、签名 URL 或 cookies。
- LRCLIB、MusicBrainz、网易云现有错误测试继续覆盖映射结果。

## 9. 设置兼容与迁移

- `Settings::lyrics_source` 默认 `SourceId("lrclib")`，`lookup_source` 默认 `SourceId("musicbrainz")`。
- 旧 `settings.json` 中的 `"lookup_source": "netease"`、`"lyrics_source": "lrclib"` 可直接反序列化为字符串。
- 移除了旧的 `LookupSource` / `LyricsSource` 枚举（或保留为兼容别名并标记 deprecated），所有业务代码使用 `SourceId`。
- 设置校验按**用途能力**而不是仅按注册表成员判断：
  - `lookup_source` 必须指向 `capabilities.metadata == true` 的来源；否则回退到元数据默认来源（MusicBrainz）。
  - `lyrics_source` 必须指向 `capabilities.lyrics == true` 的来源；否则回退到歌词默认来源（LRCLIB）。
  - 例如 `lookup_source = "lrclib"` 或 `lyrics_source = "musicbrainz"` 都视为无效并回退；未知 ID 同样回退。
- 加载时若值无效，应用时回退到对应默认来源并记录一次警告；保存设置时写回有效默认值，避免反复警告。
- 现有 `Settings` 的 `app_id` / `private_key` 字段保持原样，`netease-session.json` 格式与文件位置不变。

## 10. 分阶段实施

### 阶段 0：行为基线与保护

- 保留并确认现有测试全部通过。
- 为以下行为补测试基线：
  - 元数据来源顺序与默认来源
  - 歌词来源顺序（LRCLIB 在前）与默认 LRCLIB
  - 来源切换持久化
  - 歌曲查询/歌词查询弹窗、预览、下载
  - 网易云未配置凭证、未登录、登录失效流程

### 阶段 1：统一模型、错误、注册表

- 新增 `src/sources/{mod,model,error,registry}.rs`。
- 将 `LookupOutcome` 和歌词候选模型集中到 `sources::model`；在旧模块保留兼容导出，避免一次改动所有引用。
- `Settings` 来源字段改为 `SourceId`，补未知 ID 回退和旧配置测试。
- 引入 `SourceRegistry::builtin()` 和来源描述/能力。

### 阶段 2：迁移三个 Provider 适配器

- LRCLIB：实现 `LyricProvider`，删除 `lrclib.rs` 中仅服务于旧 UI 的转换假设。
- MusicBrainz：实现 `MetadataProvider` 包装现有 `search` / `resolve_candidate` / `fetch_thumbnail`。
- 网易云：实现 `MetadataProvider` + `LyricProvider` 包装现有搜索/解析/歌词逻辑；保留开放平台签名与 LRC 清理逻辑。
- 删除 `app.rs` 中 `CandidateItem`、`FetchedPage`、`netease_lyric_candidates` 等来源专用转换代码。

### 阶段 3：认证抽离与通用登录 UI

- 新增 `src/auth/`：`AuthManager` 持有会话与登录任务生命周期；`NeteaseAuthDriver` 封装状态计算、扫码创建/轮询与持久化数据转换。
- 迁移网易云账号状态判断、二维码登录后台任务（含 `seq` 代次校验）与会话持久化调用；Provider 只拿 `AuthSnapshot`。
- 实现统一的认证错误编排规则（前置硬校验、`LoginRequired` 清 token 并打开 QR、`NotAuthorized` 仅报错）。
- `AuthStatus` 改为语义枚举，界面文案统一走 `Texts`；抽通用账号状态/登录控件，歌曲查询栏和歌词查询栏复用。
- 保留二维码弹窗和现有测试场景。

### 阶段 4：UI 通用化与清理

- 来源选择栏由注册表生成；标题/描述/徽标全部读取描述与 i18n。
- 元数据候选项弹窗使用统一 `MetadataCandidate` 和 Provider 调用。
- 歌词弹窗使用统一 `LyricCandidate`，移除来源专用转换。
- 清理旧的来源枚举分支、旧转换函数和重复 i18n 方法。
- 补 `docs/adding-a-source.md`：说明新增来源需要实现的 trait、注册位置、文案、错误映射和测试模板。

## 11. 测试策略

- **Provider 单元测试**：现有 `musicbrainz.rs`、`netease.rs`、`lrclib.rs` 的 mock server 测试保留；新增 `sources::*` 适配层的查询/解析/错误映射测试。
- **注册表测试**：内置来源顺序、默认来源、能力判断、未知 ID 回退。
- **设置测试**：旧 JSON 字符串值读取、保存、未知来源回退、用途能力不匹配回退（如元数据来源为 `lrclib`、歌词来源为 `musicbrainz`）。
- **错误安全测试**：各 Provider 的错误映射不泄露 token、签名、完整签名 URL、cookie 和私钥；`SourceError.detail` 仅含安全信息。
- **UI 测试**：
  - 元数据来源切换/分页/选择候选填充
  - 歌词来源切换/预览/匹配排序/下载/同目录 `.lrc`
  - 网易云认证状态：未配置、未登录、扫码登录、令牌失效、退出登录
  - 认证错误编排：前置校验失败不发起网络请求；`LoginRequired` 清 token 并打开二维码弹窗；`NotAuthorized` 仅显示错误
  - 切换界面语言后已打开的认证状态/二维码弹窗文案同步更新
  - 渲染树元素 ID 兼容
  - 继续利用现有 headless GPUI 测试；新增 UI 渲染注意避免引入重复 a11y Label ID
- **运行验证**：`cargo test` 全量通过；`cargo run -- --demo` 调试构建启动不栈溢出。

## 12. 风险与应对

| 风险 | 应对 |
| --- | --- |
| `app.rs` 重构导致调试构建栈溢出 | 保持小函数拆分和 `#[inline(never)]`；每阶段编译并运行 UI 测试 |
| Provider trait 对象和 `Send + Sync` 约束导致编译复杂 | 只把纯数据/凭据快照传入后台任务，不捕获 `Window`/`Context`；用 `Arc` 共享 Provider |
| 网易云登录/轮询任务与 UI 状态竞争 | 保留 `seq` 代次校验；认证层维护单一生效任务，旧结果丢弃 |
| 设置兼容性问题 | 来源 ID 使用字符串透明序列化；未知值回退默认；增加旧配置测试 |
| 错误文案丢失来源细节 | `SourceError` 保留 kind/detail 和来源名称，i18n 映射覆盖现有错误测试 |
| 迁移期间新旧模型并存造成混乱 | 分阶段迁移，先兼容导出再删除旧类型；每阶段只迁一个来源并跑测试 |
| 循环渲染重复 a11y ID | 所有循环内 Label 显式唯一 ID；保留现有 UI 测试 |

## 13. 完成标准

- `Settings` 和 UI 通过 `SourceId` + `SourceRegistry` 驱动，不再在 `app.rs` 中出现针对具体来源的 `match` 分支（认证流程内部实现除外）。
- 网易云账号状态控件与二维码登录逻辑只维护一份，歌曲栏与歌词栏复用。
- 增加一个来源只需要新增适配器、注册表条目和文案；不修改候选项弹窗/歌词弹窗核心逻辑。
- 现有功能、界面 ID、三语文案、设置兼容性和测试全部保持通过。
- 新增 `docs/adding-a-source.md` 接入说明。
