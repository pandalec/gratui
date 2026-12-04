use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use crate::config::Config;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GradleTask {
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    pub deprecated: bool,
}

#[derive(Debug, Clone)]
pub struct GradleCheck {
    pub is_gradle_project: bool,
    pub has_gradlew: bool,
    pub has_gradle: bool,
    pub gradlew_path: Option<String>,
    pub gradle_path: Option<String>,
    pub directory: String,
}

impl GradleCheck {
    pub fn get_command(&self, config: &Config) -> Option<&str> {
        if config.prefer_gradle_wrapper && self.has_gradlew {
            return self.gradlew_path.as_deref();
        }
        if self.has_gradle {
            return self.gradle_path.as_deref();
        }
        if self.has_gradlew {
            return self.gradlew_path.as_deref();
        }
        None
    }
}

pub fn check_gradle(dir: &Path) -> GradleCheck {
    let dir_str = dir.display().to_string();

    let build_gradle = dir.join("build.gradle");
    let build_gradle_kts = dir.join("build.gradle.kts");
    let is_gradle_project = build_gradle.exists() || build_gradle_kts.exists();

    let gradlew_path = dir.join("gradlew");
    let has_gradlew = gradlew_path.exists() && gradlew_path.is_file();

    let gradle_path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|path| {
            let gradle = path.join("gradle");
            if gradle.exists() && gradle.is_file() {
                Some(gradle.display().to_string())
            } else {
                None
            }
        })
    });
    let has_gradle = gradle_path.is_some();

    let gradlew_path_str = if has_gradlew {
        Some(gradlew_path.display().to_string())
    } else {
        None
    };

    GradleCheck {
        is_gradle_project,
        has_gradlew,
        has_gradle,
        gradlew_path: gradlew_path_str,
        gradle_path,
        directory: dir_str,
    }
}

pub fn get_gradle_tasks_output(
    gradle_cmd: &str,
    working_dir: &Path,
    all_tasks: bool,
) -> io::Result<String> {
    let mut command = Command::new(gradle_cmd);
    command.arg("tasks");
    if all_tasks {
        command.arg("--all");
    }
    let output = command
        .current_dir(working_dir)
        .output()
        .map_err(io::Error::other)?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    // Older gradle versions reject --all; retry without it.
    if all_tasks && (stderr.contains("--all") || stderr.contains("Unknown command-line option")) {
        let output = Command::new(gradle_cmd)
            .arg("tasks")
            .current_dir(working_dir)
            .output()
            .map_err(io::Error::other)?;

        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).to_string());
        }
        return Err(io::Error::other(String::from_utf8_lossy(&output.stderr)));
    }

    Err(io::Error::other(stderr.to_string()))
}

fn parse_gradle_tasks(lines: Vec<&str>) -> Vec<GradleTask> {
    let mut tasks = Vec::new();
    let mut found_separator = false;
    let mut after_empty_line = false;
    let mut category = String::new();
    let deprecated_string = " [deprecated]";

    for line in lines {
        let line = line.trim();

        if line.is_empty() {
            found_separator = false;
            after_empty_line = true;
            category.clear();
            continue;
        }

        if line.starts_with(|c: char| c.is_alphabetic()) && after_empty_line {
            after_empty_line = false;
            category = line.strip_suffix(" tasks").unwrap_or(line).to_string();
            continue;
        }

        if line.chars().all(|c| c == '-') {
            found_separator = true;
            continue;
        }

        if found_separator && !after_empty_line && !category.is_empty() {
            let deprecated = line.ends_with(deprecated_string);

            let (name, description) = match line.split_once(" - ") {
                Some((name, description)) => (
                    name.trim().to_string(),
                    Some(
                        description
                            .replace(deprecated_string, "")
                            .trim()
                            .to_string(),
                    ),
                ),
                None => (line.to_string(), None),
            };

            tasks.push(GradleTask {
                category: category.clone(),
                name,
                description,
                deprecated,
            });
        }
    }

    tasks
}

pub fn load_gradle_tasks(
    gradle_cmd: &str,
    working_dir: &Path,
    all_tasks: bool,
) -> io::Result<Vec<GradleTask>> {
    let stdout = get_gradle_tasks_output(gradle_cmd, working_dir, all_tasks)?;
    let mut tasks = parse_gradle_tasks(stdout.lines().collect());
    tasks.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tasks)
}

pub type TaskLoadResult = io::Result<Vec<GradleTask>>;

// Gradle can take seconds on a cold daemon; the loader runs in the
// background so it never blocks the UI.
pub fn spawn_task_loader(
    gradle_cmd: &str,
    working_dir: &Path,
    all_tasks: bool,
) -> Receiver<TaskLoadResult> {
    let (tx, rx) = mpsc::channel();
    let cmd = gradle_cmd.to_string();
    let dir = working_dir.to_path_buf();
    thread::spawn(move || {
        let _ = tx.send(load_gradle_tasks(&cmd, &dir, all_tasks));
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(category: &str, name: &str, description: Option<&str>, deprecated: bool) -> GradleTask {
        GradleTask {
            category: category.to_string(),
            name: name.to_string(),
            description: description.map(|d| d.to_string()),
            deprecated,
        }
    }

    #[test]
    fn parses_tasks_with_categories_and_deprecation() {
        let output = r#"Picked up _JAVA_OPTIONS: -Dawt.useSystemAAFontSettings=lcd_hrgb -Dswing.aatext=true
Reusing configuration cache.

> Task :tasks

------------------------------------------------------------
Tasks runnable from root project 'gradle-test'
------------------------------------------------------------

Build Setup tasks
-----------------
init - Initializes a new Gradle build.
updateDaemonJvm - Generates or updates the Gradle Daemon JVM criteria.
wrapper - Generates Gradle wrapper files.

Help tasks
----------
artifactTransforms - Displays the Artifact Transforms that can be executed in root project 'gradle-test'.
buildEnvironment - Displays all buildscript dependencies declared in root project 'gradle-test'.
dependencies - Displays all dependencies declared in root project 'gradle-test'.
dependencyInsight - Displays the insight into the specific dependency declared in root project 'gradle-test'.
help - Displays a help message.
javaToolchains - Displays the detected java toolchains.
kotlinDslAccessorsReport - Prints the Kotlin code for accessing the currently available project extensions and conventions.
outgoingVariants - Displays the outgoing variants of root project 'gradle-test'.
projects - Displays the sub-projects of root project 'gradle-test'.
properties - Displays the properties of root project 'gradle-test'.
resolvableConfigurations - Displays the configurations that can be resolved in root project 'gradle-test'.
tasks - Displays the tasks runnable from root project 'gradle-test'.

Other tasks
-----------
components - Displays the components produced by root project 'gradle-test'. [deprecated]
dependentComponents - Displays the dependent components of components in root project 'gradle-test'. [deprecated]
model - Displays the configuration model of root project 'gradle-test'. [deprecated]
prepareKotlinBuildScriptModel

BUILD SUCCESSFUL in 577ms
1 actionable task: 1 executed
Configuration cache entry reused."#;
        let expected = vec![
            task(
                "Build Setup",
                "init",
                Some("Initializes a new Gradle build."),
                false,
            ),
            task(
                "Build Setup",
                "updateDaemonJvm",
                Some("Generates or updates the Gradle Daemon JVM criteria."),
                false,
            ),
            task(
                "Build Setup",
                "wrapper",
                Some("Generates Gradle wrapper files."),
                false,
            ),
            task(
                "Help",
                "artifactTransforms",
                Some(
                    "Displays the Artifact Transforms that can be executed in root project 'gradle-test'.",
                ),
                false,
            ),
            task(
                "Help",
                "buildEnvironment",
                Some(
                    "Displays all buildscript dependencies declared in root project 'gradle-test'.",
                ),
                false,
            ),
            task(
                "Help",
                "dependencies",
                Some("Displays all dependencies declared in root project 'gradle-test'."),
                false,
            ),
            task(
                "Help",
                "dependencyInsight",
                Some(
                    "Displays the insight into the specific dependency declared in root project 'gradle-test'.",
                ),
                false,
            ),
            task("Help", "help", Some("Displays a help message."), false),
            task(
                "Help",
                "javaToolchains",
                Some("Displays the detected java toolchains."),
                false,
            ),
            task(
                "Help",
                "kotlinDslAccessorsReport",
                Some(
                    "Prints the Kotlin code for accessing the currently available project extensions and conventions.",
                ),
                false,
            ),
            task(
                "Help",
                "outgoingVariants",
                Some("Displays the outgoing variants of root project 'gradle-test'."),
                false,
            ),
            task(
                "Help",
                "projects",
                Some("Displays the sub-projects of root project 'gradle-test'."),
                false,
            ),
            task(
                "Help",
                "properties",
                Some("Displays the properties of root project 'gradle-test'."),
                false,
            ),
            task(
                "Help",
                "resolvableConfigurations",
                Some(
                    "Displays the configurations that can be resolved in root project 'gradle-test'.",
                ),
                false,
            ),
            task(
                "Help",
                "tasks",
                Some("Displays the tasks runnable from root project 'gradle-test'."),
                false,
            ),
            task(
                "Other",
                "components",
                Some("Displays the components produced by root project 'gradle-test'."),
                true,
            ),
            task(
                "Other",
                "dependentComponents",
                Some(
                    "Displays the dependent components of components in root project 'gradle-test'.",
                ),
                true,
            ),
            task(
                "Other",
                "model",
                Some("Displays the configuration model of root project 'gradle-test'."),
                true,
            ),
            task("Other", "prepareKotlinBuildScriptModel", None, false),
        ];
        assert_eq!(parse_gradle_tasks(output.lines().collect()), expected);
    }
}
