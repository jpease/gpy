use super::*;

/// One unambiguous, idiomatic source file per renderable language.
const RENDERABLE_LANGUAGE_FIXTURES: &[(&str, &str, &str)] = &[
    (
        "c",
        "core.c",
        "#include <stdio.h>\n\nint main(void) {\n    printf(\"hello\\n\");\n    return 0;\n}\n",
    ),
    (
        "cpp",
        "engine.cpp",
        "#include <iostream>\n\nnamespace engine {\nint run() {\n    std::cout << \"hello\" << std::endl;\n    return 0;\n}\n}\n",
    ),
    (
        "csharp",
        "Program.cs",
        "using System;\n\nnamespace Demo {\n    public class Program {\n        public static void Main(string[] args) {\n            Console.WriteLine(\"hello\");\n        }\n    }\n}\n",
    ),
    (
        "elixir",
        "app.ex",
        "defmodule App do\n  def greet(name) do\n    IO.puts(\"hello #{name}\")\n  end\nend\n",
    ),
    (
        "erlang",
        "server.erl",
        "-module(server).\n-export([start/0]).\n\nstart() ->\n    io:format(\"hello~n\").\n",
    ),
    (
        "fish",
        "prompt.fish",
        "function gpy_prompt --description 'demo'\n    set -l branch (git branch --show-current)\n    echo $branch\nend\n",
    ),
    (
        "go",
        "server.go",
        "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(\"hello\")\n}\n",
    ),
    (
        "java",
        "Main.java",
        "package demo;\n\npublic class Main {\n    public static void main(String[] args) {\n        System.out.println(\"hello\");\n    }\n}\n",
    ),
    (
        "node",
        "index.js",
        "const os = require('os');\n\nfunction main() {\n  console.log(os.platform());\n}\n\nmain();\n",
    ),
    (
        "php",
        "index.php",
        "<?php\n\nfunction greet(string $name): string {\n    return \"hello $name\";\n}\n\necho greet('world');\n",
    ),
    (
        "python",
        "app.py",
        "import os\n\n\ndef main() -> None:\n    print(os.getcwd())\n\n\nif __name__ == \"__main__\":\n    main()\n",
    ),
    (
        "ruby",
        "app.rb",
        "require 'json'\n\nclass Greeter\n  def greet(name)\n    puts \"hello #{name}\"\n  end\nend\n",
    ),
    (
        "rust",
        "main.rs",
        "use std::io;\n\nfn main() -> io::Result<()> {\n    println!(\"hello\");\n    Ok(())\n}\n",
    ),
    (
        "swift",
        "App.swift",
        "import Foundation\n\nstruct App {\n    func greet(_ name: String) {\n        print(\"hello \\(name)\")\n    }\n}\n",
    ),
];

fn create_repo_with_contents(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempdir().expect("create temp dir");
    for (name, contents) in files {
        let file_path = dir.path().join(name);
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).expect("create fixture parent dir");
        }
        fs::write(&file_path, contents).expect("write fixture file");
    }
    dir
}

/// A corpus covering all 14 renderable languages yields canonical names.
#[test]
fn content_scan_names_every_renderable_language() {
    let files: Vec<(&str, &str)> = RENDERABLE_LANGUAGE_FIXTURES
        .iter()
        .map(|(_, name, contents)| (*name, *contents))
        .collect();
    let dir = create_repo_with_contents(&files);

    let detected = Detector::detect_directory(dir.path());
    let mut names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();
    names.sort_unstable();

    let mut expected: Vec<&str> = RENDERABLE_LANGUAGE_FIXTURES
        .iter()
        .map(|(canonical, ..)| *canonical)
        .collect();
    expected.sort_unstable();

    assert_eq!(
        names, expected,
        "every renderable language fixture must resolve to its canonical name"
    );
    for lang in &detected {
        assert_eq!(
            lang.file_count, 1,
            "each canonical should account for exactly its one fixture file: {lang:?}"
        );
        assert!(
            lang.total_bytes > 0,
            "each canonical should carry a non-zero byte total: {lang:?}"
        );
    }
}

/// `.h` is ambiguous (C/C++/Objective-C); C wins on static priority alone, so
/// this pins that the fallback actually reads the file.
#[test]
fn cpp_header_is_not_resolved_by_static_language_priority() {
    let header = "#include <iostream>\n#include <vector>\n\nnamespace demo {\nclass Widget {\npublic:\n    void render() const;\n};\n}\n";
    let dir = create_repo_with_contents(&[("widget.h", header)]);

    let detected = Detector::detect_file(&dir.path().join("widget.h"))
        .expect("detection should not error")
        .expect("a .h file with C++ contents should resolve to a language");
    assert_eq!(
        detected.name, "cpp",
        "a C++ header must be disambiguated by its contents, not by C's higher \
         static priority"
    );

    let scanned = Detector::detect_directory(dir.path());
    let names: Vec<&str> = scanned.iter().map(|lang| lang.name.as_str()).collect();
    assert!(
        names.contains(&"cpp") && !names.contains(&"c"),
        "the directory scan must reach the same answer as single-file detection: {names:?}"
    );
}

/// No extension or filename match: the zero-candidate fallback reads the shebang.
#[test]
fn extensionless_shebang_script_resolves_to_python() {
    let dir = create_repo_with_contents(&[(
        "bootstrap",
        "#!/usr/bin/env python3\nimport sys\n\nprint(sys.version)\n",
    )]);

    let detected = Detector::detect_directory(dir.path());
    let names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["python"],
        "an extensionless `#!/usr/bin/env python3` script must resolve to python"
    );
}

/// Extension decides before the shebang, so a Ruby-shebang `.py` is Python.
#[test]
fn extension_wins_over_shebang_for_mislabelled_script() {
    let dir = create_repo_with_contents(&[(
        "script.py",
        "#!/usr/bin/env ruby\nputs 'this file lies about its interpreter'\n",
    )]);

    let detected = Detector::detect_directory(dir.path());
    let names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["python"],
        "`.py` must win over a conflicting shebang: {names:?}"
    );
}

/// The walk applies linguist's vendor/documentation exclusions, which change
/// both the language set and every confidence ratio.
#[test]
fn vendored_and_documentation_paths_are_excluded_from_the_scan() {
    let rust = "fn main() {\n    println!(\"hello\");\n}\n";
    let dir = create_repo_with_contents(&[
        ("main.rs", rust),
        ("vendor/bundled.rs", rust),
        ("node_modules/pkg/index.js", "module.exports = 42;\n"),
        ("README.md", "# Demo\n\nSome prose about the project.\n"),
    ]);

    let detected = Detector::detect_directory(dir.path());
    let names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["rust"],
        "vendor/, node_modules/ and README.md must all be excluded: {names:?}"
    );

    let rust_lang = detected.first().expect("rust entry present");
    assert_eq!(
        rust_lang.file_count, 1,
        "only the top-level main.rs should be counted, not vendor/bundled.rs"
    );
}

/// `detect_file` reports name, file count, and byte size for a single file.
#[test]
fn detect_file_reports_single_file_metrics() {
    let source = "fn main() {\n    println!(\"hello\");\n}\n";
    let dir = create_repo_with_contents(&[("main.rs", source)]);

    let detected = Detector::detect_file(&dir.path().join("main.rs"))
        .expect("detection should not error")
        .expect("main.rs should resolve to a language");

    assert_eq!(detected.name, "rust");
    assert_eq!(detected.file_count, 1);
    assert!((detected.confidence - 1.0).abs() < f32::EPSILON);
    assert_eq!(
        detected.total_bytes,
        u64::try_from(source.len()).expect("source length fits in u64")
    );
}

/// A file no matcher recognizes yields `Ok(None)`, not an error.
#[test]
fn detect_file_returns_none_for_an_unrecognized_file() {
    let dir = create_repo_with_contents(&[("notes.zzzunknown", "plain text, no language\n")]);

    let detected = Detector::detect_file(&dir.path().join("notes.zzzunknown"))
        .expect("an unrecognized file is not an error");
    assert!(
        detected.is_none(),
        "an unrecognized file must yield None: {detected:?}"
    );
}
