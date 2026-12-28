# Adding a query source

Tag Tune 的歌曲信息查询和歌词查询都由 `src/sources/` 中的来源适配器和 `SourceRegistry` 驱动。新增来源通常不需要修改 `app.rs` 的查询栏、候选项弹窗或歌词弹窗核心逻辑。

## 1. 新建适配器

在 `src/sources/<id>.rs` 中实现需要的能力：

- `MetadataProvider`：歌曲信息搜索、候选缩略图、候选项解析
- `LyricProvider`：歌词搜索
- 详情见 `src/sources/provider.rs`

同步阻塞式网络调用由应用放到 `cx.background_executor()` 执行。使用 `ProviderContext` 中传入的凭据/认证快照，不要把 `Window`、`App` 或 `Context` 传入后台任务。

## 2. 定义 `SourceDescriptor`

```rust
SourceDescriptor {
    id: SourceId::new("your-source"),
    icon: SourceIcon::Badge("YS"),
    order: 2,
    capabilities: SourceCapabilities {
        metadata: true,
        lyrics: false,
        metadata_paging: true,
        metadata_thumbnails: true,
        metadata_resolution: true,
        ..Default::default()
    },
    auth: None, // 需要登录时使用 Some(AuthKind::QrLogin)
}
```

`order` 决定同一用途下的来源按钮顺序；能力决定来源是否出现在歌曲查询栏或歌词查询栏、是否分页等。

## 3. 注册来源

在 `SourceRegistry::builtin()`（`src/sources/registry.rs`）添加 `SourceEntry`，填入描述信息和实现 trait 的 `Arc`。

## 4. 补充文案

在 `src/i18n.rs` 的 `Texts` 中为来源 ID 增加：

- `source_short_name`（按钮短名称，可在固定分支中增加）
- `source_name`（完整名称）
- `source_metadata_title` / `source_metadata_hint`（如果要支持歌曲信息查询）
- `source_lyrics_title` / `source_lyrics_hint`（如果要支持歌词查询）

未专门配置的来源有通用回退文案，但建议为新来源补齐英/简/繁三语。

## 5. 错误映射

将底层错误转换为 `SourceError`，映射到 `SourceErrorKind`。`SourceError.detail` 只能包含安全的诊断信息，不得包含 token、签名、完整签名 URL、cookie 或私钥。

## 6. 测试

至少补充：

1. Provider 适配器单元测试：descriptor/能力、参数校验、错误映射、错误 payload 返回 `InvalidCandidate`。
2. 使用本地 mock HTTP server 测试请求参数、签名/认证头、响应解析（不要访问真实网络）。
3. 如果支持认证，测试 `AuthManager::status`、登录失效与退出流程。

## 7. 认证来源

需要登录的来源还需要：

- 在 `SourceDescriptor.auth` 中声明认证类型
- 在 `src/auth/` 增加对应认证状态/会话驱动，由应用级 `AuthManager` 持有会话和登录任务生命周期
- 确保查询前 `AuthManager` 做硬性校验，`LoginRequired` 统一清除用户 token 并打开登录弹窗，`NotAuthorized` 只显示错误
- 认证状态只返回语义枚举，界面文案通过 `Texts` 按当前语言生成
