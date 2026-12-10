use std::{fs, path::Path};

#[test]
fn each_shipped_skill_carries_its_cli_release_in_metadata() {
    let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let expected = format!("  kraken_cli_version: \"{}\"", env!("CARGO_PKG_VERSION"));
    for entry in fs::read_dir(skills).unwrap() {
        let path = entry.unwrap().path().join("SKILL.md");
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let metadata: Vec<_> = text
            .lines()
            .skip(1)
            .take_while(|line| *line != "---")
            .skip_while(|line| *line != "metadata:")
            .skip(1)
            .take_while(|line| line.starts_with("  "))
            .filter(|line| line.starts_with("  kraken_cli_version:"))
            .collect();
        assert_eq!(metadata, [expected.as_str()], "{}", path.display());
    }
}
