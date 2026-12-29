#![allow(clippy::unwrap_used, clippy::expect_used)]

use mttx_definitions::{
    Allowance, AndroidMode, AndroidSupport, AppleSupport, Availability, Choice, Definition,
    DefinitionKind, FORMAT, MANIFEST_FILE, Manifest, Scope, Setting, Source, ValueType,
    WindowsAccess, WindowsEdition, WindowsFormat, WindowsNode, WindowsSupport, bundle,
    check_definition, check_source, load, load_bundle, load_dir, read_dir,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mttx_source::{Node, SourceFile, decode_node};
use serde_json::json;

const TEXTS: &[&str] = &[
    "Allows camera",
    "Plain text",
    "Colon: inside",
    "# not a comment",
    "Quote \"here\" and 'there'",
    "Unicode é",
];
const KINDS: &[DefinitionKind] = &[
    DefinitionKind::ApplePayload,
    DefinitionKind::AppleDeclaration,
    DefinitionKind::WindowsCsp,
    DefinitionKind::AndroidSetting,
    DefinitionKind::AndroidAppConfig,
    DefinitionKind::MattraxConfig,
];
const SCALARS: &[ValueType] = &[
    ValueType::Bool,
    ValueType::Int,
    ValueType::Real,
    ValueType::String,
    ValueType::Data,
    ValueType::Date,
    ValueType::Any,
];
const CONTAINERS: &[ValueType] = &[ValueType::Array, ValueType::Dict];
const WORDS: &[&str] = &["alpha", "beta", "gamma"];

struct Input<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn byte(&mut self) -> u8 {
        let byte = self.bytes.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        byte
    }

    fn flag(&mut self) -> bool {
        self.byte() % 2 == 0
    }

    fn below(&mut self, bound: u8) -> u8 {
        self.byte() % bound
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[usize::from(self.byte()) % items.len()]
    }

    fn subset<T: Copy>(&mut self, items: &[T]) -> Vec<T> {
        items.iter().copied().filter(|_| self.flag()).collect()
    }

    fn text(&mut self) -> Option<String> {
        self.flag().then(|| self.pick(TEXTS).to_owned())
    }
}

fn source(input: &mut Input<'_>) -> Source {
    let mut version = format!(
        "{}.{}.{}",
        input.below(10),
        input.below(10),
        input.below(10)
    );
    if input.flag() {
        version.push_str("-rc.1");
    }
    let manifest = Manifest {
        format: 1,
        name: input
            .pick(&["example", "mattrax/configurations"])
            .to_owned(),
        version,
        description: input.text(),
    };
    let count = input.below(5);
    let definitions = (0..count).map(|index| definition(input, index)).collect();
    Source {
        manifest,
        definitions,
    }
}

fn definition(input: &mut Input<'_>, index: u8) -> Definition {
    let kind = input.pick(KINDS);
    let availability = availability(input, kind);
    let windowed = kind == DefinitionKind::WindowsCsp;
    let settings = settings(input, &availability, windowed, 0);
    Definition {
        id: format!("gen/{index}"),
        kind,
        target: format!("target.{index}"),
        title: format!("Definition {index}"),
        description: input.text(),
        documentation: input.flag().then(|| format!("https://example.com/{index}")),
        availability,
        settings,
    }
}

fn availability(input: &mut Input<'_>, kind: DefinitionKind) -> Availability {
    let mut availability = Availability::default();
    if !input.flag() {
        return availability;
    }
    match kind {
        DefinitionKind::ApplePayload | DefinitionKind::AppleDeclaration => {
            availability.ios = Some(Box::new(apple_support(input)));
            if input.flag() {
                availability.macos = Some(Box::new(apple_support(input)));
            }
        }
        DefinitionKind::WindowsCsp => availability.windows = Some(Box::new(windows_support(input))),
        DefinitionKind::AndroidSetting | DefinitionKind::AndroidAppConfig => {
            availability.android = Some(Box::new(android_support(input)));
        }
        DefinitionKind::MattraxConfig => {}
    }
    availability
}

fn apple_support(input: &mut Input<'_>) -> AppleSupport {
    AppleSupport {
        supported: true,
        introduced: input.flag().then(|| format!("14.{}", input.below(10))),
        deprecated: input.flag().then_some("17.0".to_owned()),
        removed: input.flag().then_some("18.0".to_owned()),
        supervised: input.flag(),
        automated_enrollment: input.flag(),
        user_approved: input.flag(),
        scopes: input.subset(&[Scope::Device, Scope::User]),
        user_enrollment: input.flag().then(|| {
            input.pick(&[
                Allowance::Allowed,
                Allowance::Forbidden,
                Allowance::Required,
            ])
        }),
        shared_ipad: None,
    }
}

fn windows_support(input: &mut Input<'_>) -> WindowsSupport {
    WindowsSupport {
        supported: true,
        introduced: input
            .flag()
            .then(|| format!("10.0.{}", 19041 + u32::from(input.byte()))),
        deprecated: input.flag().then_some("10.0.22631".to_owned()),
        removed: None,
        editions: input.subset(&[
            WindowsEdition::Home,
            WindowsEdition::Pro,
            WindowsEdition::Enterprise,
            WindowsEdition::Education,
        ]),
        scopes: input.subset(&[Scope::Device, Scope::User]),
    }
}

fn android_support(input: &mut Input<'_>) -> AndroidSupport {
    AndroidSupport {
        supported: true,
        introduced: input.flag().then(|| 26 + u32::from(input.below(5))),
        deprecated: input.flag().then_some(33),
        removed: input.flag().then_some(35),
        modes: input.subset(&[AndroidMode::WorkProfile, AndroidMode::DeviceOwner]),
        scopes: input.subset(&[Scope::Device, Scope::User]),
    }
}

fn settings(
    input: &mut Input<'_>,
    availability: &Availability,
    windowed: bool,
    depth: u8,
) -> Vec<Setting> {
    let count = input.below(4);
    (0..count)
        .map(|index| {
            let mut setting = new_setting(input, availability, depth);
            setting.key = format!("k{index}");
            if windowed {
                setting.windows = Some(windows_node(input, setting.value_type));
            }
            setting
        })
        .collect()
}

fn new_setting(input: &mut Input<'_>, availability: &Availability, depth: u8) -> Setting {
    let value_type = if depth < 2 && input.flag() {
        input.pick(CONTAINERS)
    } else {
        input.pick(SCALARS)
    };
    let mut setting = Setting {
        key: String::new(),
        value_type,
        title: input.text(),
        description: input.text(),
        required: input.flag(),
        default: None,
        min: None,
        max: None,
        min_length: None,
        max_length: None,
        pattern: None,
        values: Vec::new(),
        items: None,
        settings: Vec::new(),
        windows: None,
        availability: if input.flag() {
            availability.clone()
        } else {
            Availability::default()
        },
    };
    match value_type {
        ValueType::Bool => {
            if input.flag() {
                setting.default = Some(json!(input.flag()));
            }
        }
        ValueType::Int => {
            let low = i32::from(input.byte()) - 100;
            let high = low + i32::from(input.below(50));
            setting.min = Some(f64::from(low));
            setting.max = Some(f64::from(high));
            let bounds = if high > low {
                vec![low, high]
            } else {
                vec![low]
            };
            if input.flag() {
                setting.values = bounds
                    .into_iter()
                    .map(|value| Choice {
                        value: json!(value),
                        title: input.text(),
                    })
                    .collect();
            }
            setting.default = match setting.values.first() {
                Some(choice) => Some(choice.value.clone()),
                None => input
                    .flag()
                    .then(|| json!(low + (i32::from(input.below(50)) % (high - low + 1)))),
            };
        }
        ValueType::Real => {
            let low = f64::from(input.byte()) / 2.0 - 50.0;
            let high = low + f64::from(input.below(40)) / 2.0;
            setting.min = Some(low);
            setting.max = Some(high);
            let bounds = if high > low {
                vec![low, high]
            } else {
                vec![low]
            };
            if input.flag() {
                setting.values = bounds
                    .into_iter()
                    .map(|value| Choice {
                        value: json!(value),
                        title: None,
                    })
                    .collect();
            }
            setting.default = match setting.values.first() {
                Some(choice) => Some(choice.value.clone()),
                None => input.flag().then(|| json!(low)),
            };
        }
        ValueType::String => {
            setting.values = input
                .subset(WORDS)
                .into_iter()
                .map(|word| Choice {
                    value: json!(word),
                    title: None,
                })
                .collect();
            if input.flag() {
                setting.pattern = Some("^[a-z]+$".to_owned());
            }
            if input.flag() {
                setting.min_length = Some(1);
            }
            if input.flag() {
                setting.max_length = Some(5);
            }
            setting.default = match setting.values.first() {
                Some(choice) => Some(choice.value.clone()),
                None => input.flag().then(|| json!("beta")),
            };
        }
        ValueType::Data => {
            if input.flag() {
                setting.min_length = Some(1);
            }
            if input.flag() {
                setting.max_length = Some(64);
            }
        }
        ValueType::Date => {}
        ValueType::Any => {
            if input.flag() {
                setting.default = Some(json!({ "enabled": true }));
            }
        }
        ValueType::Array => {
            if input.flag() {
                setting.min_length = Some(1);
            }
            if input.flag() {
                setting.max_length = Some(4);
            }
            setting.items = Some(Box::new(new_setting(input, availability, depth + 1)));
        }
        ValueType::Dict => {
            setting.settings = settings(input, availability, false, depth + 1);
        }
    }
    setting
}

fn windows_node(input: &mut Input<'_>, value_type: ValueType) -> WindowsNode {
    let format = match value_type {
        ValueType::Int => WindowsFormat::Int,
        ValueType::Bool => WindowsFormat::Bool,
        ValueType::Real => WindowsFormat::Float,
        ValueType::Data => WindowsFormat::B64,
        ValueType::Date => WindowsFormat::Chr,
        ValueType::Any => WindowsFormat::Null,
        ValueType::String | ValueType::Array | ValueType::Dict => {
            input.pick(&[WindowsFormat::Chr, WindowsFormat::Xml])
        }
    };
    WindowsNode {
        format,
        access: input.subset(&[
            WindowsAccess::Add,
            WindowsAccess::Get,
            WindowsAccess::Replace,
            WindowsAccess::Delete,
            WindowsAccess::Exec,
        ]),
    }
}

fn assert_valid(source: &Source) {
    for definition in &source.definitions {
        let problems = check_definition(definition);
        assert!(problems.is_empty(), "{problems:?}");
    }
    let problems = check_source(&source.manifest, &source.definitions);
    assert!(problems.is_empty(), "{problems:?}");
}

fn directory(source: &Source) -> Vec<SourceFile> {
    let mut files = vec![SourceFile::new(
        MANIFEST_FILE,
        serde_norway::to_string(&source.manifest).unwrap(),
    )];
    for (index, definition) in source.definitions.iter().enumerate() {
        files.push(SourceFile::new(
            format!("definitions/{index}.yaml"),
            serde_norway::to_string(definition).unwrap(),
        ));
    }
    files
}

#[tear_pbt::test]
fn directory_form_round_trips(bytes: Vec<u8>) {
    let source = source(&mut Input::new(&bytes));
    assert_valid(&source);
    let loaded = load(directory(&source));
    assert!(
        loaded.diagnostics.is_empty(),
        "{}",
        loaded.diagnostics.render()
    );
    assert_eq!(loaded.source, Some(source));
}

#[tear_pbt::test]
fn parallel_directory_load_equals_sequential_load(bytes: Vec<u8>) {
    let source = source(&mut Input::new(&bytes));
    let mut files = directory(&source);
    let bases: Vec<String> = files.iter().map(|file| file.source.clone()).collect();
    let extra =
        16usize.saturating_sub(files.len()) + usize::from(bytes.first().copied().unwrap_or(0) % 8);
    for index in 0..extra {
        let text = mutated(
            &bases[index % bases.len()],
            bytes.get(index..).unwrap_or(&[]),
        );
        let path = if index % 3 == 0 {
            format!("nested/{MANIFEST_FILE}")
        } else {
            format!("definitions/extra-{index}.yaml")
        };
        files.push(SourceFile::new(path, text));
    }

    let root = write_directory(&files);
    let sequential = load(read_dir(&root).expect("scratch directory is readable"));
    let parallel = load_dir(&root).expect("scratch directory is readable");
    std::fs::remove_dir_all(&root).expect("scratch directory is removed");

    assert_eq!(parallel.source, sequential.source);
    assert_eq!(
        parallel.diagnostics.render(),
        sequential.diagnostics.render()
    );
    assert_eq!(
        parallel.diagnostics.iter().collect::<Vec<_>>(),
        sequential.diagnostics.iter().collect::<Vec<_>>()
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "the property loads a definition source from disk, so its files are written to a scratch directory"
)]
fn write_directory(files: &[SourceFile]) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "mttx-definitions-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    for file in files {
        let path = root.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("files have a parent directory"))
            .expect("scratch directory is writable");
        std::fs::write(&path, &file.source).expect("scratch file is writable");
    }
    root
}

#[tear_pbt::test]
fn bundle_round_trips(bytes: Vec<u8>) {
    let source = source(&mut Input::new(&bytes));
    assert_valid(&source);
    assert_eq!(load_bundle(&bundle(&source)), Ok(source));
}

#[tear_pbt::test]
fn load_never_panics_on_arbitrary_text(bytes: Vec<u8>) {
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let files = directory(&source(&mut Input::new(&bytes)));

    let mut with_text_manifest = files.clone();
    with_text_manifest[0] = SourceFile::new(MANIFEST_FILE, text.clone());
    let _ = load(with_text_manifest);

    let mut with_text_definition = files;
    with_text_definition.push(SourceFile::new("definitions/text.yaml", text));
    let _ = load(with_text_definition);
}

const MUTATIONS: &[char] = &[
    '0', '7', '-', '.', ':', '"', '\'', '[', ']', '{', '}', '!', '~', '\n', ' ', 'n', 'x', '#',
    '*', '&',
];

fn mutated(text: &str, bytes: &[u8]) -> String {
    let mut characters: Vec<char> = text.chars().collect();
    for &[first, second] in bytes.as_chunks::<2>().0 {
        if characters.is_empty() {
            break;
        }
        let position = usize::from(first) % characters.len();
        characters[position] = MUTATIONS[usize::from(second) % MUTATIONS.len()];
    }
    characters.into_iter().collect()
}

#[tear_pbt::test]
fn serialised_definitions_decode_without_a_json_tree(bytes: Vec<u8>) {
    let source = source(&mut Input::new(&bytes));
    for definition in &source.definitions {
        let text = serde_norway::to_string(definition).unwrap();
        let root = Node::parse(Path::new("definition.yaml"), &text, &mut Vec::new()).unwrap();
        assert_eq!(decode_node::<Definition>(&root).as_ref(), Some(definition));
    }
}

#[tear_pbt::test]
fn direct_decoding_agrees_with_the_json_form_on_mutated_text(bytes: Vec<u8>) {
    let source = source(&mut Input::new(&bytes));
    for definition in &source.definitions {
        let text = serde_norway::to_string(definition).unwrap();
        let candidate = mutated(&text, &bytes);
        let Some(root) = Node::parse(Path::new("definition.yaml"), &candidate, &mut Vec::new())
        else {
            continue;
        };
        if let Some(decoded) = decode_node::<Definition>(&root) {
            let via_json = root
                .to_json(&mut Vec::new())
                .and_then(|value| serde_json::from_value::<Definition>(value).ok());
            assert_eq!(Some(decoded), via_json, "{candidate}");
        }
    }
}

#[tear_pbt::test]
fn load_bundle_never_panics_on_arbitrary_bytes(bytes: Vec<u8>) {
    let _ = load_bundle(&bytes);
}

const BUNDLE_MUTATIONS: &[u8] = b"0123456789-.eE+:,\"{}[]ntf ";

fn mutated_bundle(encoded: &[u8], bytes: &[u8]) -> Vec<u8> {
    let mut out = encoded.to_vec();
    for &[first, second] in bytes.as_chunks::<2>().0 {
        if out.is_empty() {
            break;
        }
        let position = usize::from(first) % out.len();
        out[position] = BUNDLE_MUTATIONS[usize::from(second) % BUNDLE_MUTATIONS.len()];
    }
    out
}

fn reference_load_bundle(bytes: &[u8]) -> Result<Source, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| format!("invalid bundle: {error}"))?;
    if let Some(format) = value
        .pointer("/manifest/format")
        .and_then(serde_json::Value::as_u64)
        .filter(|format| *format > FORMAT)
    {
        return Err(format!(
            "this source uses definition format {format}, but this version of mttx only understands format {FORMAT}; upgrade mttx to use this source"
        ));
    }
    let source: Source =
        serde_path_to_error::deserialize(value).map_err(|error| error.to_string())?;
    let mut problems = Vec::new();
    for (position, definition) in source.definitions.iter().enumerate() {
        for problem in check_definition(definition) {
            problems.push(format!(
                "definitions/{position}{}: {}",
                problem.pointer, problem.message
            ));
        }
    }
    for (owner, problem) in check_source(&source.manifest, &source.definitions) {
        let location = match owner {
            Some(position) => format!("definitions/{position}"),
            None => "manifest".to_owned(),
        };
        problems.push(format!(
            "{location}{}: {}",
            problem.pointer, problem.message
        ));
    }
    if problems.is_empty() {
        Ok(source)
    } else {
        Err(problems.join("\n"))
    }
}

#[tear_pbt::test]
fn load_bundle_agrees_with_the_value_path_on_arbitrary_bytes(bytes: Vec<u8>) {
    assert_eq!(load_bundle(&bytes), reference_load_bundle(&bytes));
}

#[tear_pbt::test]
fn load_bundle_agrees_with_the_value_path_on_mutated_bundles(bytes: Vec<u8>) {
    let source = source(&mut Input::new(&bytes));
    let mutated = mutated_bundle(&bundle(&source), &bytes);
    assert_eq!(load_bundle(&mutated), reference_load_bundle(&mutated));
}

#[tear_pbt::test]
fn load_bundle_agrees_with_the_value_path_on_any_format_number(bytes: Vec<u8>) {
    let mut source = source(&mut Input::new(&bytes));
    source.manifest.format = u64::from(bytes.first().copied().unwrap_or(0));
    let encoded = bundle(&source);
    assert_eq!(load_bundle(&encoded), reference_load_bundle(&encoded));
}
