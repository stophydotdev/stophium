//! A session's browser through the real binary: it must outlive the command that started it,
//! even once its stderr has no reader.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::Command;
    use std::thread;
    use std::time::Duration;

    use serde_json::Value;

    fn stophium(home: &Path, chrome: &Path, words: &[&str]) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_stophium"))
            .arg("--json")
            .args(words)
            .current_dir(home)
            .env("STOPHIUM_HOME", home.join("home"))
            .env("STOPHIUM_CHROME", chrome)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|error| panic!("{words:?}: {error}: {stderr}"))
    }

    #[test]
    fn a_browser_that_logs_to_stderr_outlives_the_command_that_started_it() {
        let real = std::env::var("STOPHIUM_CHROME")
            .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
        let home = std::env::temp_dir().join(format!("stophium-detached-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let chrome = home.join("chrome");
        let script = format!("#!/bin/sh\nexec '{real}' --enable-logging=stderr --v=1 \"$@\"\n");
        fs::write(&chrome, script).unwrap();
        fs::set_permissions(&chrome, fs::Permissions::from_mode(0o755)).unwrap();

        stophium(
            &home,
            &chrome,
            &["open", "data:text/html,<title>first</title>"],
        );
        thread::sleep(Duration::from_secs(2));
        for page in ["second", "third"] {
            let url = format!("data:text/html,<title>{page}</title>");
            stophium(&home, &chrome, &["open", &url]);
            let title = stophium(&home, &chrome, &["get", "title"]);
            assert!(title.to_string().contains(page), "{title}");
        }
        stophium(&home, &chrome, &["close"]);
        fs::remove_dir_all(&home).ok();
    }
}
