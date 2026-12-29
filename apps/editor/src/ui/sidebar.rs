//! The sidebar: the top actions and the project's files and components.

use std::path::Path;

use serde_json::Value;

use mttx_policy::DocumentKind;
use rune::{Cursor, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Placement, Popover,
    Select, Switch, TextInput,
};
use rune_theme_opencode::icons::{
    OPEN_FILE, OUTLINE_CHEVRON_DOWN, OUTLINE_CHEVRON_RIGHT, OUTLINE_TRASH, PLUS, SLIDERS,
};

use crate::commands::{self, Cmd, MAC};
use crate::document::Kind;
use crate::state::{Popup, Route, State, Workspace};
use crate::target::VersionMode;
use crate::ui::ctx::Ctx;
use crate::ui::{Mark, ROW_H, Tone, glyphs, logos};

const ACTION_H: f32 = 28.0;
const RADIUS: f32 = 6.0;

impl State {
    pub fn sidebar_view(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let mut panel = col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .padding(8.0)
            .pr(0.0)
            .gap(8.0)
            .child(s.sidebar_actions(k, ctx.layer));
        if let Some(workspace) = &s.workspace {
            panel = panel.child(s.sidebar_files(k, ctx.layer, workspace));
        } else if s.doc.is_some() {
            panel = panel.child(s.sidebar_standalone(k));
        }
        panel
    }

    fn sidebar_standalone(&self, k: &Kit) -> El {
        let s = self;
        let collapsed = s.collapsed.contains("sidebar:files");
        let mut section =
            col()
                .key("sidebar:files-section")
                .w_full()
                .gap(2.0)
                .child(s.sidebar_disclosure(
                    k,
                    "sidebar:files".to_owned(),
                    "Project",
                    s.mod_heading(k, "Project"),
                    None,
                    collapsed,
                ));
        if !collapsed {
            let mut list = col().key("sidebar:files-list").w_full().gap(2.0);
            if let Some(doc) = &s.doc {
                if let Some(path) = &doc.path {
                    list = list.child(s.sidebar_file_row(k, None, path, Some(doc.kind)));
                } else {
                    list = list.child(
                        row()
                            .w_full()
                            .h(ROW_H)
                            .px(6.0)
                            .gap(8.0)
                            .center_y()
                            .child(s.mod_mark(k, s.mod_platform(doc.kind).mark, true))
                            .child(s.mod_strong(k, "Untitled")),
                    );
                }
            }
            section = section.child(list);
        }
        section
    }

    fn sidebar_actions(&self, k: &Kit, layer: &mut Vec<El>) -> El {
        let s = self;
        let new_menu = Popover::new("sidebar:new-menu")
            .trigger(
                s.sidebar_action(k, "sidebar:new", &PLUS, "New", "mod+n", false)
                    .on_press(|s: &mut State| s.toggle_popup(Popup::New)),
            )
            .placement(Placement::Right)
            .padding(4.0)
            .width(220.0)
            .open(s.open_popup == Some(Popup::New))
            .on_close(|s: &mut State| s.close_popup())
            .child(
                col()
                    .w_full()
                    .gap(2.0)
                    .child(s.sidebar_choice(
                        k,
                        "new:apple",
                        Some(Mark::Logo(&logos::APPLE)),
                        "Apple profile",
                        "mod+alt+1",
                        |s: &mut State, tx: &mut Tx| s.menus_run(Cmd::NewApple, tx),
                    ))
                    .child(s.sidebar_choice(
                        k,
                        "new:windows",
                        Some(Mark::Logo(&logos::WINDOWS)),
                        "Windows policy",
                        "mod+alt+2",
                        |s: &mut State, tx: &mut Tx| s.menus_run(Cmd::NewWindows, tx),
                    ))
                    .child(s.sidebar_choice(
                        k,
                        "new:android",
                        Some(Mark::Logo(&logos::ANDROID)),
                        "Android policy",
                        "mod+alt+3",
                        |s: &mut State, tx: &mut Tx| s.menus_run(Cmd::NewAndroid, tx),
                    )),
            )
            .build(k, layer);
        let home = s
            .sidebar_action(
                k,
                "sidebar:home",
                &glyphs::HOME,
                "Home",
                "mod+shift+h",
                s.route == Route::Home,
            )
            .on_press(|s: &mut State| s.show_home());
        let open = s.sidebar_open_row(k, layer);
        col()
            .key("sidebar:actions")
            .w_full()
            .gap(2.0)
            .child(new_menu)
            .child(home)
            .child(open)
    }

    fn sidebar_open_row(&self, k: &Kit, layer: &mut Vec<El>) -> El {
        let s = self;
        if MAC {
            return s
                .sidebar_action(k, "sidebar:open", &OPEN_FILE, "Open", "mod+o", false)
                .on_press(|s: &mut State, tx: &mut Tx| s.ask_open_any(tx));
        }
        Popover::new("sidebar:open-menu")
            .trigger(
                s.sidebar_action(k, "sidebar:open", &OPEN_FILE, "Open", "mod+o", false)
                    .on_press(|s: &mut State| s.toggle_popup(Popup::Open)),
            )
            .placement(Placement::Right)
            .padding(4.0)
            .width(220.0)
            .open(s.open_popup == Some(Popup::Open))
            .on_close(|s: &mut State| s.close_popup())
            .child(
                col()
                    .w_full()
                    .gap(2.0)
                    .child(s.sidebar_choice(
                        k,
                        "open:file",
                        None,
                        "File…",
                        "",
                        |s: &mut State, tx: &mut Tx| s.ask_open(tx, false),
                    ))
                    .child(s.sidebar_choice(
                        k,
                        "open:folder",
                        None,
                        "Folder…",
                        "mod+shift+o",
                        |s: &mut State, tx: &mut Tx| s.ask_open_folder(tx),
                    )),
            )
            .build(k, layer)
    }

    fn sidebar_files(&self, k: &Kit, layer: &mut Vec<El>, workspace: &Workspace) -> El {
        let s = self;
        let collapsed = s.collapsed.contains("sidebar:files");
        let mut section = col().key("sidebar:files-section").w_full().gap(2.0).child(
            s.sidebar_disclosure(
                k,
                "sidebar:files".to_owned(),
                &workspace
                    .folder_name()
                    .unwrap_or_else(|| "Files".to_owned()),
                s.sidebar_files_title(k, workspace),
                Some(s.mod_close_button(k, "Close folder", "close-folder")),
                collapsed,
            ),
        );
        if !collapsed {
            let mut list = col()
                .key("sidebar:files-list")
                .w_full()
                .gap(2.0)
                .child(s.sidebar_file_row(k, None, &workspace.config, Some(Kind::Config)));
            if !workspace.policies.is_empty() {
                list = list.child(
                    row()
                        .w_full()
                        .h(24.0)
                        .px(6.0)
                        .items_end()
                        .child(s.mod_heading(k, "Components")),
                );
            }
            for (index, (path, _)) in workspace.policies.iter().enumerate() {
                list = list.child(s.sidebar_file_row(k, Some(index), path, Kind::from_path(path)));
                if s.expanded_component == Some(index) {
                    list =
                        list.child(s.sidebar_component_options(k, layer, workspace, index, path));
                }
            }
            section = section.child(list);
        }
        section
    }

    fn sidebar_file_row(
        &self,
        k: &Kit,
        component: Option<usize>,
        path: &Path,
        kind: Option<Kind>,
    ) -> El {
        let s = self;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let open = s.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(path);
        let dirty =
            s.drafts.contains_key(path) || (open && s.doc.as_ref().is_some_and(|doc| doc.dirty));
        let glyph = kind.map_or(Mark::Tile("?"), |kind| s.mod_platform(kind).mark);
        let path_buf = path.to_path_buf();
        let row_key = match component {
            Some(index) => format!("sidebar:component:{index}"),
            None => format!("sidebar:file:{}", path.display()),
        };
        let mut item = row()
            .key(row_key)
            .w_full()
            .h(ROW_H)
            .px(5.0)
            .gap(6.0)
            .center_y()
            .radius(RADIUS)
            .hover_group()
            .hover(k.c.hover)
            .press(k.c.pressed)
            .focusable(true)
            .label(name.clone())
            .cursor(Cursor::Pointer)
            .help(path.display().to_string())
            .on_press(move |s: &mut State| s.open_from_sidebar(path_buf.clone()));
        if open {
            item = item.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .radius(RADIUS)
                    .fill(k.c.layer_02)
                    .matched("sidebar-selection")
                    .matched_in_place(),
            );
        }
        item = item.child(s.mod_mark(k, glyph, open).key("badge")).child(
            text(name)
                .key("name")
                .font(k.ty.text_small)
                .color(if open { k.c.text_strong } else { k.c.text_base })
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
        if let Some(index) = component {
            item = item.child(
                IconButton::new(&SLIDERS)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .help("Component options")
                    .on_press(move |s: &mut State| s.toggle_component_options(index))
                    .build(k)
                    .key(format!("component-options-toggle:{index}"))
                    .group_opacity(0.0, 1.0),
            );
        }
        let (count, error) = s.sidebar_problems(path, open);
        if count > 0 {
            let tone = if error { Tone::Danger } else { Tone::Warning };
            item = item.child(s.mod_count(k, count, tone).key("count"));
        }
        if dirty {
            item = item.child(s.mod_dot(k.c.icon_base, 6.0).key("dirty"));
        }
        item
    }

    fn sidebar_component_options(
        &self,
        k: &Kit,
        layer: &mut Vec<El>,
        workspace: &Workspace,
        index: usize,
        path: &Path,
    ) -> El {
        let s = self;
        let entry = workspace
            .source_json
            .get("policies")
            .and_then(Value::as_array)
            .and_then(|policies| policies.get(index))
            .cloned()
            .unwrap_or(Value::Null);
        let path_kind = Kind::from_path(path);
        let explicit_kind = entry.pointer("/kind").and_then(Value::as_str);
        let apple = match path_kind {
            Some(Kind::Policy(
                DocumentKind::AppleYaml
                | DocumentKind::AppleProfile
                | DocumentKind::AppleDeclaration,
            )) => true,
            Some(Kind::Policy(_)) => false,
            _ => explicit_kind.is_some(),
        };
        let effective_kind = explicit_kind.or(match path_kind {
            Some(Kind::Policy(DocumentKind::AppleProfile)) => Some("profile"),
            Some(Kind::Policy(DocumentKind::AppleYaml)) => Some("yaml_profile"),
            Some(Kind::Policy(DocumentKind::AppleDeclaration)) => Some("declaration"),
            _ => None,
        });
        let raw = entry
            .pointer("/raw")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let show_raw = effective_kind == Some("profile") || raw;
        let validate = entry
            .pointer("/validate")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let raw_switch = Switch::new(raw)
            .label("Raw")
            .hide_label()
            .on_toggle(move |s: &mut State| s.set_component_bool(index, "raw", !raw, false))
            .build(k);
        let validate_switch = Switch::new(validate)
            .label("Validate")
            .hide_label()
            .on_toggle(move |s: &mut State| {
                s.set_component_bool(index, "validate", !validate, true)
            })
            .build(k);
        let mut options = col()
            .key(format!("component-options:{index}"))
            .w_full()
            .gap(4.0)
            .pl(14.0)
            .py(4.0);
        if show_raw {
            options = options.child(s.component_switch_row(k, "Raw", raw_switch));
        }
        options = options.child(s.component_switch_row(k, "Validate", validate_switch));
        if apple {
            let kind_key = format!("component:{index}:kind");
            let kind_value = entry
                .pointer("/kind")
                .and_then(Value::as_str)
                .unwrap_or("auto");
            let kind_labels: Vec<String> = [
                "Auto",
                "Profile",
                "YAML profile",
                "Declaration",
                "Certificate",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            let kind_current = match kind_value {
                "profile" => "Profile",
                "yaml_profile" => "YAML profile",
                "declaration" => "Declaration",
                "certificate" => "Certificate",
                _ => "Auto",
            };
            let kind_toggle = kind_key.clone();
            let kind_select = Select::new(kind_key.clone(), kind_labels.as_slice())
                .label("Kind")
                .current(Some(kind_current))
                .open(s.open_select.as_deref() == Some(kind_key.as_str()))
                .on_toggle(move |s: &mut State| s.toggle_select(&kind_toggle))
                .on_close(|s: &mut State| s.close_select())
                .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
                    let value = match picked {
                        "Profile" => Some("profile"),
                        "YAML profile" => Some("yaml_profile"),
                        "Declaration" => Some("declaration"),
                        "Certificate" => Some("certificate"),
                        _ => None,
                    };
                    s.set_component_string(index, "kind", value);
                })
                .build(k, layer)
                .w_full();
            options = options.child(s.component_select_row(k, "Kind", kind_select));
            let os_key = format!("component:{index}:conditions-os");
            let os_value = entry
                .pointer("/conditions/os")
                .and_then(Value::as_str)
                .unwrap_or("any");
            let os_labels: Vec<String> = ["Any", "macOS", "iOS", "iPadOS", "tvOS", "visionOS"]
                .into_iter()
                .map(str::to_owned)
                .collect();
            let os_current = match os_value {
                "macos" => "macOS",
                "ios" => "iOS",
                "ipados" => "iPadOS",
                "tvos" => "tvOS",
                "visionos" => "visionOS",
                _ => "Any",
            };
            let os_toggle = os_key.clone();
            let os_select = Select::new(os_key.clone(), os_labels.as_slice())
                .label("OS")
                .current(Some(os_current))
                .open(s.open_select.as_deref() == Some(os_key.as_str()))
                .on_toggle(move |s: &mut State| s.toggle_select(&os_toggle))
                .on_close(|s: &mut State| s.close_select())
                .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
                    let value = match picked {
                        "macOS" => Some("macos"),
                        "iOS" => Some("ios"),
                        "iPadOS" => Some("ipados"),
                        "tvOS" => Some("tvos"),
                        "visionOS" => Some("visionos"),
                        _ => None,
                    };
                    s.set_component_string(index, "conditions/os", value);
                })
                .build(k, layer)
                .w_full();
            options = options.child(s.component_select_row(k, "OS", os_select));
            if let Some(form) = s.component_version(index) {
                let mode = form.mode;
                let mode_key = format!("component:{index}:version-mode");
                let labels: Vec<String> = VersionMode::ALL
                    .iter()
                    .map(|mode| mode.label().to_owned())
                    .collect();
                let toggle = mode_key.clone();
                let select = Select::new(mode_key.clone(), labels.as_slice())
                    .label("Version range")
                    .current(Some(mode.label()))
                    .open(s.open_select.as_deref() == Some(mode_key.as_str()))
                    .on_toggle(move |s: &mut State| s.toggle_select(&toggle))
                    .on_close(|s: &mut State| s.close_select())
                    .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
                        if let Some(mode) = VersionMode::from_label(picked) {
                            s.set_component_version_mode(index, mode);
                        }
                    })
                    .build(k, layer)
                    .w_full();
                options = options.child(s.component_select_row(k, "Range", select));
                match mode {
                    VersionMode::Any => {}
                    VersionMode::Custom => {
                        let input = TextInput::new(&form.raw)
                            .label("Version rule")
                            .placeholder(">= 14, < 18")
                            .plain()
                            .height(ROW_H)
                            .width(None)
                            .on_edit(move |s: &mut State| s.component_version_raw_mut(index))
                            .on_change(move |s: &mut State, _tx: &mut Tx| {
                                s.apply_component_version(index)
                            })
                            .build(k);
                        options = options.child(s.component_input_row(k, "Rule", input));
                    }
                    VersionMode::Between => {
                        let low = TextInput::new(&form.min)
                            .label("Lowest version")
                            .placeholder("14.0")
                            .plain()
                            .height(ROW_H)
                            .width(None)
                            .on_edit(move |s: &mut State| s.component_version_min_mut(index))
                            .on_change(move |s: &mut State, _tx: &mut Tx| {
                                s.apply_component_version(index)
                            })
                            .build(k);
                        let high = TextInput::new(&form.max)
                            .label("Highest version")
                            .placeholder("18.0")
                            .plain()
                            .height(ROW_H)
                            .width(None)
                            .on_edit(move |s: &mut State| s.component_version_max_mut(index))
                            .on_change(move |s: &mut State, _tx: &mut Tx| {
                                s.apply_component_version(index)
                            })
                            .build(k);
                        options = options.child(
                            row()
                                .w_full()
                                .gap(4.0)
                                .child(low.grow(1.0).min_w(0.0))
                                .child(high.grow(1.0).min_w(0.0)),
                        );
                    }
                    _ => {
                        let input = TextInput::new(&form.min)
                            .label("Version")
                            .placeholder("14.0")
                            .plain()
                            .height(ROW_H)
                            .width(None)
                            .on_edit(move |s: &mut State| s.component_version_min_mut(index))
                            .on_change(move |s: &mut State, _tx: &mut Tx| {
                                s.apply_component_version(index)
                            })
                            .build(k);
                        options = options.child(s.component_input_row(k, "Version", input));
                    }
                }
                if let Some(error) = form.error() {
                    options =
                        options.child(text(error).font(k.ty.text_xsmall).color(k.c.danger.fg));
                } else if let Ok(Some(constraint)) = form.constraint() {
                    options = options.child(s.mod_faint(k, format!("Matches {constraint}")));
                }
            }
        }
        let remove_path = path.to_path_buf();
        options = options.child(
            Button::new("Remove from project")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .leading(icon(&OUTLINE_TRASH, 14.0).color(k.c.danger.fg))
                .on_press(move |s: &mut State| s.remove_component(index, &remove_path))
                .build(k)
                .key(format!("component-remove:{index}")),
        );
        options
    }

    fn component_switch_row(&self, k: &Kit, label: &str, control: El) -> El {
        let s = self;
        row()
            .w_full()
            .h(ROW_H)
            .gap(8.0)
            .center_y()
            .child(s.mod_muted(k, label.to_owned()).grow(1.0))
            .child(control)
    }

    fn component_select_row(&self, k: &Kit, label: &str, control: El) -> El {
        let s = self;
        row()
            .w_full()
            .min_h(ROW_H)
            .gap(8.0)
            .center_y()
            .child(s.mod_muted(k, label.to_owned()).w(64.0))
            .child(control.grow(1.0).min_w(0.0))
    }

    fn component_input_row(&self, k: &Kit, label: &str, control: El) -> El {
        let s = self;
        row()
            .w_full()
            .min_h(ROW_H)
            .gap(8.0)
            .center_y()
            .child(s.mod_muted(k, label.to_owned()).w(64.0))
            .child(control.grow(1.0).min_w(0.0))
    }

    fn sidebar_problems(&self, path: &Path, open: bool) -> (usize, bool) {
        let s = self;
        s.problems
            .iter()
            .filter(|problem| match &problem.file {
                Some(file) => file.as_path() == path,
                None => open,
            })
            .fold((0, false), |(count, error), problem| {
                (count + 1, error || problem.error)
            })
    }
}

impl State {
    fn sidebar_action(
        &self,
        k: &Kit,
        key: &str,
        glyph: &'static Icon,
        label: &str,
        spec: &str,
        selected: bool,
    ) -> El {
        let s = self;
        let mut item = row()
            .key(key.to_owned())
            .w_full()
            .h(ACTION_H)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(RADIUS)
            .hover_group()
            .hover(k.c.hover)
            .press(k.c.pressed)
            .focusable(true)
            .label(label.to_owned())
            .cursor(Cursor::Pointer)
            .child(
                icon(glyph, 16.0)
                    .color(if selected {
                        k.c.icon_base
                    } else {
                        k.c.icon_muted
                    })
                    .group_color(k.c.icon_base),
            )
            .child(
                text(label.to_owned())
                    .font(k.ty.text_small_medium)
                    .color(if selected {
                        k.c.text_strong
                    } else {
                        k.c.text_weak
                    })
                    .group_color(k.c.text_base),
            )
            .child(s.mod_spacer())
            .child(s.mod_faint(k, commands::shortcut_label(spec, MAC)));
        if selected {
            item = item.fill(k.c.layer_02);
        }
        item
    }
    fn sidebar_choice(
        &self,
        k: &Kit,
        key: &str,
        mark: Option<Mark>,
        label: &str,
        spec: &str,
        press: impl Fn(&mut State, &mut Tx) + 'static,
    ) -> El {
        let s = self;
        let mut item = row()
            .key(format!("sidebar:choice:{key}"))
            .w_full()
            .h(ROW_H)
            .px(6.0)
            .gap(8.0)
            .center_y()
            .radius(RADIUS)
            .hover(k.c.hover)
            .press(k.c.pressed)
            .focusable(true)
            .label(label.to_owned())
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.close_popup();
                press(s, tx);
            });
        if let Some(mark) = mark {
            item = item.child(s.mod_mark(k, mark, false));
        }
        item = item
            .child(s.mod_label(k, label.to_owned()))
            .child(s.mod_spacer());
        if !spec.is_empty() {
            item = item.child(s.mod_faint(k, commands::shortcut_label(spec, MAC)));
        }
        item
    }
    fn sidebar_files_title(&self, k: &Kit, workspace: &Workspace) -> El {
        let s = self;
        let name = workspace
            .folder_name()
            .unwrap_or_else(|| "Files".to_owned());
        s.mod_heading(k, &name)
    }
    fn sidebar_disclosure(
        &self,
        k: &Kit,
        key: String,
        label: &str,
        title: El,
        end: Option<El>,
        collapsed: bool,
    ) -> El {
        let s = self;
        let toggle = key.clone();
        let chevron = if collapsed {
            &OUTLINE_CHEVRON_RIGHT
        } else {
            &OUTLINE_CHEVRON_DOWN
        };
        let mut item = row()
            .key(key)
            .hover_group()
            .w_full()
            .h(ROW_H)
            .px(6.0)
            .gap(4.0)
            .center_y()
            .radius(RADIUS)
            .focusable(true)
            .label(label.to_owned())
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.toggle_collapsed(&toggle))
            .child(icon(chevron, 16.0).color(k.c.icon_faint))
            .child(title)
            .child(s.mod_spacer());
        if let Some(end) = end {
            item = item.child(end);
        }
        item
    }
}
