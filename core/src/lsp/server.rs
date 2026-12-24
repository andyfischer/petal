//! The LSP server — dispatches JSON-RPC messages to handlers.

use serde_json::Value;

use crate::lsp::docs::{document_item, hover_markdown};
use crate::lsp::document::{
    self, Definition, DefinitionKind, DocumentStore, KEYWORDS, identifier_at_position,
    qualifier_at_position,
};
use crate::lsp::lsp_types::*;
use crate::lsp::members::Origin;
use crate::lsp::position::PositionEncoding;
use crate::lsp::protocol::*;

pub struct Server {
    initialized: bool,
    documents: DocumentStore,
    /// The unit the client counts columns in, agreed in `initialize`.
    /// Positions are converted to code points as a request is read and back
    /// as a reply is written; see [`crate::lsp::position`].
    encoding: PositionEncoding,
}

impl Server {
    pub fn new() -> Self {
        Self {
            initialized: false,
            documents: DocumentStore::new(),
            encoding: PositionEncoding::default(),
        }
    }

    /// The text of the file at `uri`: the open document's, else the file on
    /// disk. For converting a range in it to the client's encoding.
    fn text_of(&self, uri: &str) -> Option<String> {
        if let Some(doc) = self.documents.get(uri) {
            return Some(doc.text.clone());
        }
        crate::source_fs::read_to_string(document::uri_to_path(uri)?).ok()
    }

    /// A code-point range in the file at `uri`, in the client's encoding.
    fn range_out(&self, uri: &str, range: Range) -> Range {
        if self.encoding == PositionEncoding::Utf32 {
            return range;
        }
        match self.text_of(uri) {
            Some(text) => self.encoding.range_out(&text, range),
            None => range,
        }
    }

    /// A document's outline with its ranges in the client's encoding.
    fn symbols_out(&self, text: &str, symbols: &mut [DocumentSymbol]) {
        for symbol in symbols {
            symbol.range = self.encoding.range_out(text, symbol.range);
            symbol.selection_range = self.encoding.range_out(text, symbol.selection_range);
            self.symbols_out(text, &mut symbol.children);
        }
    }

    /// Process one JSON-RPC message and return any outgoing messages (responses
    /// and/or notifications). The caller is responsible for framing
    /// (Content-Length headers) and transport.
    pub fn handle_message(&mut self, json: &str) -> Vec<OutgoingMessage> {
        let msg: RpcMessage = match serde_json::from_str(json) {
            Ok(m) => m,
            Err(_) => return Vec::new(),
        };

        if msg.is_request() {
            self.handle_request(msg)
        } else if msg.is_notification() {
            self.handle_notification(msg)
        } else {
            Vec::new()
        }
    }

    // -----------------------------------------------------------------------
    // Request dispatch
    // -----------------------------------------------------------------------

    fn handle_request(&mut self, msg: RpcMessage) -> Vec<OutgoingMessage> {
        let id = msg.id.unwrap();
        let method = msg.method.as_deref().unwrap();
        let params = msg.params.unwrap_or(Value::Null);

        match method {
            "initialize" => self.handle_initialize(id, params),
            "shutdown" => {
                vec![OutgoingMessage::Response(RpcResponse::ok(id, Value::Null))]
            }
            "textDocument/hover" => {
                if !self.initialized {
                    return vec![OutgoingMessage::Response(RpcResponse::err(
                        id,
                        SERVER_NOT_INITIALIZED,
                        "Server not initialized".into(),
                    ))];
                }
                self.handle_hover(id, params)
            }
            "textDocument/definition" => {
                if !self.initialized {
                    return vec![OutgoingMessage::Response(RpcResponse::err(
                        id,
                        SERVER_NOT_INITIALIZED,
                        "Server not initialized".into(),
                    ))];
                }
                self.handle_definition(id, params)
            }
            "textDocument/completion" => {
                if !self.initialized {
                    return vec![OutgoingMessage::Response(RpcResponse::err(
                        id,
                        SERVER_NOT_INITIALIZED,
                        "Server not initialized".into(),
                    ))];
                }
                self.handle_completion(id, params)
            }
            "textDocument/documentSymbol" => {
                if !self.initialized {
                    return vec![OutgoingMessage::Response(RpcResponse::err(
                        id,
                        SERVER_NOT_INITIALIZED,
                        "Server not initialized".into(),
                    ))];
                }
                self.handle_document_symbol(id, params)
            }
            "textDocument/foldingRange" => {
                if !self.initialized {
                    return vec![OutgoingMessage::Response(RpcResponse::err(
                        id,
                        SERVER_NOT_INITIALIZED,
                        "Server not initialized".into(),
                    ))];
                }
                self.handle_folding_range(id, params)
            }
            _ => vec![OutgoingMessage::Response(RpcResponse::err(
                id,
                METHOD_NOT_FOUND,
                format!("Method not found: {method}"),
            ))],
        }
    }

    // -----------------------------------------------------------------------
    // Notification dispatch
    // -----------------------------------------------------------------------

    fn handle_notification(&mut self, msg: RpcMessage) -> Vec<OutgoingMessage> {
        let method = msg.method.as_deref().unwrap();
        let params = msg.params.unwrap_or(Value::Null);

        match method {
            "initialized" => Vec::new(),
            "exit" => Vec::new(),
            "textDocument/didOpen" => self.handle_did_open(params),
            "textDocument/didChange" => self.handle_did_change(params),
            "textDocument/didClose" => self.handle_did_close(params),
            _ => Vec::new(),
        }
    }

    // -----------------------------------------------------------------------
    // Initialize
    // -----------------------------------------------------------------------

    fn handle_initialize(&mut self, id: Value, params: Value) -> Vec<OutgoingMessage> {
        self.initialized = true;
        let capabilities = params.get("capabilities").cloned().unwrap_or(Value::Null);
        self.encoding = PositionEncoding::negotiate(&capabilities);
        let result = InitializeResult {
            capabilities: ServerCapabilities {
                position_encoding: Some(self.encoding.name().to_string()),
                text_document_sync: Some(TextDocumentSyncOptions {
                    open_close: true,
                    change: TEXT_DOCUMENT_SYNC_FULL,
                }),
                hover_provider: Some(true),
                definition_provider: Some(true),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![".".to_string(), "/".to_string(), "@".to_string()]),
                }),
                document_symbol_provider: Some(true),
                folding_range_provider: Some(true),
            },
        };
        vec![OutgoingMessage::Response(RpcResponse::ok(
            id,
            serde_json::to_value(result).unwrap(),
        ))]
    }

    // -----------------------------------------------------------------------
    // Document sync
    // -----------------------------------------------------------------------

    fn handle_did_open(&mut self, params: Value) -> Vec<OutgoingMessage> {
        let p: DidOpenTextDocumentParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };
        self.documents.open(
            p.text_document.uri.clone(),
            p.text_document.version,
            p.text_document.text,
        );
        self.publish_diagnostics(&p.text_document.uri)
    }

    fn handle_did_change(&mut self, params: Value) -> Vec<OutgoingMessage> {
        let p: DidChangeTextDocumentParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };
        if let Some(change) = p.content_changes.into_iter().last() {
            self.documents
                .change(&p.text_document.uri, p.text_document.version, change.text);
        }
        self.publish_diagnostics(&p.text_document.uri)
    }

    fn handle_did_close(&mut self, params: Value) -> Vec<OutgoingMessage> {
        let p: DidCloseTextDocumentParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };
        let uri = p.text_document.uri;
        self.documents.close(&uri);
        vec![OutgoingMessage::Notification(RpcNotification::new(
            "textDocument/publishDiagnostics",
            serde_json::to_value(PublishDiagnosticsParams {
                uri,
                diagnostics: Vec::new(),
            })
            .unwrap(),
        ))]
    }

    fn publish_diagnostics(&self, uri: &str) -> Vec<OutgoingMessage> {
        let diagnostics = self
            .documents
            .get(uri)
            .map(|d| {
                let mut diagnostics = d.analysis.diagnostics.clone();
                for diagnostic in &mut diagnostics {
                    diagnostic.range = self.encoding.range_out(&d.text, diagnostic.range);
                    for related in diagnostic.related_information.iter_mut().flatten() {
                        related.location.range =
                            self.range_out(&related.location.uri, related.location.range);
                    }
                }
                diagnostics
            })
            .unwrap_or_default();
        vec![OutgoingMessage::Notification(RpcNotification::new(
            "textDocument/publishDiagnostics",
            serde_json::to_value(PublishDiagnosticsParams {
                uri: uri.to_string(),
                diagnostics,
            })
            .unwrap(),
        ))]
    }

    // -----------------------------------------------------------------------
    // Hover
    // -----------------------------------------------------------------------

    fn handle_hover(&self, id: Value, params: Value) -> Vec<OutgoingMessage> {
        let p: TextDocumentPositionParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => {
                return vec![OutgoingMessage::Response(RpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    "Invalid hover params".into(),
                ))];
            }
        };

        let doc = match self.documents.get(&p.text_document.uri) {
            Some(d) => d,
            None => return vec![OutgoingMessage::Response(RpcResponse::ok(id, Value::Null))],
        };
        let position = self.encoding.to_internal(&doc.text, p.position);

        // `@tunable`, `@const`, `@rigid`: the declaration annotation.
        if let Some(text) = document::annotation_at_position(&doc.text, position.line, position.character)
            .and_then(|name| document::annotation_hover(&name))
        {
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: text,
                },
                range: None,
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        let ident = match identifier_at_position(&doc.text, position.line, position.character) {
            Some(i) => i,
            None => return vec![OutgoingMessage::Response(RpcResponse::ok(id, Value::Null))],
        };

        let describe = |def: &Definition| {
            let kind_str = match def.kind {
                DefinitionKind::Variable | DefinitionKind::Loop => "variable",
                DefinitionKind::Function => "function",
                DefinitionKind::Enum => "enum",
                DefinitionKind::Class => "class",
                DefinitionKind::Parameter => "parameter",
            };
            let detail = def.detail.as_deref().unwrap_or("");
            if detail.is_empty() {
                format!("({kind_str}) {}", def.name)
            } else {
                format!("({kind_str}) {} {detail}", def.name)
            }
        };
        // `Kind.park`, `op.place`: a member of an enum or of a variant value.
        let member = doc.analysis.member_at(&doc.text, position);
        // (A name the enum does not have is looked up by name below, as
        // any other is.)
        if let Some(value) = member.and_then(|m| m.hover(&ident)) {
            let doc = member.and_then(|m| m.method_doc(&ident));
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: hover_markdown(&value, doc),
                },
                range: None,
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        // `m.name`: the module's export, and nothing else by that name.
        let qualified = qualifier_at_position(&doc.text, position.line, position.character)
            .and_then(|q| doc.analysis.qualifier(&q));
        if let Some(module) = qualified {
            let Some(found) = module.export(&ident) else {
                return vec![OutgoingMessage::Response(RpcResponse::ok(id, Value::Null))];
            };
            let value = format!("{}\n# from module {}", describe(&found.def), module.module);
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: hover_markdown(&value, found.def.doc.as_deref()),
                },
                range: None,
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        if let Some(def) = doc.analysis.definition_in_scope(&ident, position) {
            // A top-level declaration also says what the static-value
            // classifier makes of it.
            let value = match self.documents.static_note(&p.text_document.uri, def) {
                Some(note) => format!("{}\n# {note}", describe(def)),
                None => describe(def),
            };
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: hover_markdown(&value, def.doc.as_deref()),
                },
                range: Some(
                    self.encoding
                        .range_out(&doc.text, document::span_to_range(&def.span)),
                ),
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        // A qualifier itself (`hud` in `hud.draw`): the module, with its
        // `@module_doc`.
        if let Some(module) = doc.analysis.qualifier(&ident) {
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: hover_markdown(&format!("(module) {}", module.module), module.doc.as_deref()),
                },
                range: None,
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        // A name an import brought in: say which module it is from, since
        // nothing on the line does.
        if let Some(found) = doc.analysis.imported(&ident) {
            let from = doc
                .analysis
                .imports
                .iter()
                .find(|m| m.binds_bare(&ident) && m.export(&ident).is_some())
                .map(|m| m.module.as_str())
                .unwrap_or("");
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: hover_markdown(
                        &format!("{}\n# from module {from}", describe(&found.def)),
                        found.def.doc.as_deref(),
                    ),
                },
                range: None,
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        // A builtin: a `native fn` of the bundled `core` package, bound in
        // every file with no import.
        if let Some(def) = document::builtin_definitions().iter().find(|d| d.name == ident) {
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: hover_markdown(&format!("{}\n# builtin", describe(def)), def.doc.as_deref()),
                },
                range: None,
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        if KEYWORDS.contains(&ident.as_str()) {
            let hover = Hover {
                contents: MarkupContent {
                    kind: "markdown".to_string(),
                    value: format!("(keyword) `{ident}`"),
                },
                range: None,
            };
            return vec![OutgoingMessage::Response(RpcResponse::ok(
                id,
                serde_json::to_value(hover).unwrap(),
            ))];
        }

        vec![OutgoingMessage::Response(RpcResponse::ok(id, Value::Null))]
    }

    // -----------------------------------------------------------------------
    // Go to definition
    // -----------------------------------------------------------------------

    fn handle_definition(&self, id: Value, params: Value) -> Vec<OutgoingMessage> {
        let p: TextDocumentPositionParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => {
                return vec![OutgoingMessage::Response(RpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    "Invalid definition params".into(),
                ))];
            }
        };

        let doc = match self.documents.get(&p.text_document.uri) {
            Some(d) => d,
            None => return vec![OutgoingMessage::Response(RpcResponse::ok(id, Value::Null))],
        };
        let position = self.encoding.to_internal(&doc.text, p.position);

        let located = |uri: String, range: Range| {
            let range = self.range_out(&uri, range);
            vec![OutgoingMessage::Response(RpcResponse::ok(
                id.clone(),
                serde_json::to_value(Location { uri, range }).unwrap(),
            ))]
        };
        let nothing = || vec![OutgoingMessage::Response(RpcResponse::ok(id.clone(), Value::Null))];

        // On an import's path: the file the path names.
        if let Some(path) =
            document::import_path_at_position(&doc.text, position.line, position.character)
        {
            return match document::import_target_uri(&path, &p.text_document.uri) {
                Some(uri) => located(uri, Range::default()),
                None => nothing(),
            };
        }

        let ident = match identifier_at_position(&doc.text, position.line, position.character) {
            Some(i) => i,
            None => return nothing(),
        };

        // `Kind.park`, `op.place`: where the enum declares that member.
        // (A name the enum does not have is looked up by name below.)
        let member = doc.analysis.member_at(&doc.text, position);
        if let Some(found) = member.and_then(|member| member.declaration(&ident)) {
            let range = document::span_to_range(&found.span);
            return match found.origin {
                Origin::Here => located(p.text_document.uri.clone(), range),
                Origin::File(uri) => located(uri.to_string(), range),
                Origin::Unknown => nothing(),
            };
        }

        // `m.name`: the declaration in the module `m` stands for.
        if let Some(module) = qualifier_at_position(&doc.text, position.line, position.character)
            .and_then(|q| doc.analysis.qualifier(&q))
        {
            return match module.export(&ident) {
                Some(found) => match &found.uri {
                    Some(uri) => located(uri.clone(), document::span_to_range(&found.def.span)),
                    None => nothing(),
                },
                None => nothing(),
            };
        }

        if let Some(def) = doc.analysis.definition_in_scope(&ident, position) {
            return located(
                p.text_document.uri.clone(),
                document::span_to_range(&def.span),
            );
        }

        // A qualifier itself (`hud` in `hud.draw`): the module's file.
        if let Some(uri) = doc.analysis.qualifier(&ident).and_then(|m| m.uri.clone()) {
            return located(uri, Range::default());
        }

        // A bare name an import brought in: its declaration, in its own file.
        if let Some(found) = doc.analysis.imported(&ident)
            && let Some(uri) = &found.uri
        {
            return located(uri.clone(), document::span_to_range(&found.def.span));
        }

        nothing()
    }

    // -----------------------------------------------------------------------
    // Completion
    // -----------------------------------------------------------------------

    fn handle_completion(&self, id: Value, params: Value) -> Vec<OutgoingMessage> {
        let p: CompletionParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => {
                return vec![OutgoingMessage::Response(RpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    "Invalid completion params".into(),
                ))];
            }
        };

        let doc = match self.documents.get(&p.text_document.uri) {
            Some(d) => d,
            None => {
                return vec![OutgoingMessage::Response(RpcResponse::ok(
                    id,
                    serde_json::to_value(CompletionList {
                        is_incomplete: false,
                        items: Vec::new(),
                    })
                    .unwrap(),
                ))];
            }
        };

        let position = self.encoding.to_internal(&doc.text, p.position);

        // The identifier under the cursor, or — the usual case while typing,
        // with the cursor just past its last character — the one ending there.
        let prefix = identifier_at_position(&doc.text, position.line, position.character)
            .or_else(|| {
                let before = position.character.checked_sub(1)?;
                identifier_at_position(&doc.text, position.line, before)
            })
            .unwrap_or_default();
        let item_for = |def: &Definition, detail: Option<String>| {
            let mut item = CompletionItem {
                label: def.name.clone(),
                kind: Some(match def.kind {
                    DefinitionKind::Function => CompletionItemKind::Function,
                    DefinitionKind::Enum => CompletionItemKind::Enum,
                    DefinitionKind::Class => CompletionItemKind::Class,
                    _ => CompletionItemKind::Variable,
                }),
                detail,
                ..Default::default()
            };
            document_item(&mut item, def.doc.as_deref());
            item
        };
        let respond = |items: Vec<CompletionItem>| {
            vec![OutgoingMessage::Response(RpcResponse::ok(
                id.clone(),
                serde_json::to_value(CompletionList {
                    is_incomplete: false,
                    items,
                })
                .unwrap(),
            ))]
        };

        // After `@`: the three declaration annotations, and only those.
        if document::after_at_sign(&doc.text, position.line, position.character, &prefix) {
            return respond(
                crate::ast::ANNOTATION_NAMES
                    .iter()
                    .filter(|n| n.starts_with(&prefix))
                    .map(|n| CompletionItem {
                        label: n.to_string(),
                        kind: Some(CompletionItemKind::Keyword),
                        detail: Some(document::annotation_detail(n).to_string()),
                        ..Default::default()
                    })
                    .collect(),
            );
        }

        // On an import line: the modules that could be named there.
        if let Some(path) =
            document::import_path_prefix(&doc.text, position.line, position.character)
        {
            return respond(
                document::import_path_completions(&path, &p.text_document.uri)
                    .into_iter()
                    .map(|label| CompletionItem {
                        label,
                        kind: Some(CompletionItemKind::Variable),
                        detail: Some("module".to_string()),
                        ..Default::default()
                    })
                    .collect(),
            );
        }

        // After `Kind.`, or a variant value and a dot: the enum's members,
        // or the fields that value answers — and only those.
        if let Some(member) = doc.analysis.member_at(&doc.text, position) {
            let mut items = member.completions();
            items.retain(|item| item.label.starts_with(&prefix));
            return respond(items);
        }

        // After `m.`: what the module exports, and only that.
        if let Some(module) = qualifier_at_position(&doc.text, position.line, position.character)
            .and_then(|q| doc.analysis.qualifier(&q))
        {
            return respond(
                module
                    .exports
                    .iter()
                    .filter(|e| e.def.name.starts_with(&prefix))
                    .map(|e| item_for(&e.def, e.def.detail.clone()))
                    .collect(),
            );
        }

        let mut items: Vec<CompletionItem> = Vec::new();

        // Names the imports bind bare, and the qualifiers themselves. The
        // implicit prelude is left out of an empty-prefix list: it is every
        // `std` function, on every keystroke.
        let mut seen: std::collections::HashSet<&str> = doc
            .analysis
            .definitions
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        for module in doc.analysis.imports.iter().rev() {
            if module.implicit && prefix.is_empty() {
                continue;
            }
            if let Some(q) = &module.qualifier
                && !module.implicit
                && q.starts_with(&prefix)
                && seen.insert(q.as_str())
            {
                let mut item = CompletionItem {
                    label: q.clone(),
                    kind: Some(CompletionItemKind::Variable),
                    detail: Some(format!("module {}", module.module)),
                    ..Default::default()
                };
                document_item(&mut item, module.doc.as_deref());
                items.push(item);
            }
            for export in &module.exports {
                let name = export.def.name.as_str();
                if module.binds_bare(name) && name.starts_with(&prefix) && seen.insert(name) {
                    let detail = match &export.def.detail {
                        Some(d) => format!("{d} — {}", module.module),
                        None => module.module.clone(),
                    };
                    items.push(item_for(&export.def, Some(detail)));
                }
            }
        }

        for def in &doc.analysis.definitions {
            if !prefix.is_empty() && !def.name.starts_with(&prefix) {
                continue;
            }
            items.push(item_for(def, def.detail.clone()));
        }

        // The builtins, like the implicit prelude, once a prefix is typed.
        if !prefix.is_empty() {
            for def in document::builtin_definitions() {
                let name = def.name.as_str();
                // `_native_rect`: a declaration's private binding, not for
                // calling.
                if name.starts_with(&prefix) && !name.starts_with('_') && seen.insert(name) {
                    let detail = def.detail.as_ref().map(|d| format!("{d} — builtin"));
                    items.push(item_for(def, detail));
                }
            }
        }

        for &kw in KEYWORDS.iter() {
            if !prefix.is_empty() && !kw.starts_with(&prefix) {
                continue;
            }
            items.push(CompletionItem {
                label: kw.to_string(),
                kind: Some(CompletionItemKind::Keyword),
                ..Default::default()
            });
        }

        vec![OutgoingMessage::Response(RpcResponse::ok(
            id,
            serde_json::to_value(CompletionList {
                is_incomplete: false,
                items,
            })
            .unwrap(),
        ))]
    }
}

impl Server {
    // -----------------------------------------------------------------------
    // Document symbols
    // -----------------------------------------------------------------------

    fn handle_document_symbol(&self, id: Value, params: Value) -> Vec<OutgoingMessage> {
        let p: DocumentSymbolParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => {
                return vec![OutgoingMessage::Response(RpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    "Invalid documentSymbol params".into(),
                ))];
            }
        };
        let symbols = self
            .documents
            .get(&p.text_document.uri)
            .map(|d| {
                let mut symbols = d.analysis.symbols.clone();
                self.symbols_out(&d.text, &mut symbols);
                symbols
            })
            .unwrap_or_default();
        vec![OutgoingMessage::Response(RpcResponse::ok(
            id,
            serde_json::to_value(symbols).unwrap(),
        ))]
    }
}

impl Server {
    // -----------------------------------------------------------------------
    // Folding ranges
    // -----------------------------------------------------------------------

    /// The blocks of the document, from its parse: a block may be closed by
    /// its indentation alone, which no pairing of keywords finds. A document
    /// that does not parse right now answers `null`, so the editor keeps the
    /// folds it has.
    fn handle_folding_range(&self, id: Value, params: Value) -> Vec<OutgoingMessage> {
        let p: FoldingRangeParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(_) => {
                return vec![OutgoingMessage::Response(RpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    "Invalid foldingRange params".into(),
                ))];
            }
        };
        let ranges = self.documents.get(&p.text_document.uri).and_then(|d| {
            let (tree, _, _) = crate::rewrite::parse_ast_or_by_end(&d.text).ok()?;
            Some(crate::lsp::folding::folding_ranges(&tree, &d.text))
        });
        vec![OutgoingMessage::Response(RpcResponse::ok(
            id,
            serde_json::to_value(ranges).unwrap(),
        ))]
    }
}

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}
