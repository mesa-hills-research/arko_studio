//! Worker profiles in Settings. Users can edit their profiles in Arko's
//! folder and choose where to store profiles. Settings also lists read-only
//! profiles from recent projects and repositories.
//!
//! Studio uses `arko::profiles` to read, validate, and write the files. The
//! terminal app and sessions use the same files, so they see changes saved
//! in Settings.

use std::path::{Path, PathBuf};

use arko::profiles::{self, Author, Place, Profile, Roots};

/// A loaded profile and its source file.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub profile: Profile,
    pub file: PathBuf,
    /// Why the worker can't start with this profile. Arko may not recognize
    /// the model, or the model may not support the requested effort.
    pub note: Option<String>,
    /// Whether the profile came from the project's old `.agents/profiles`
    /// folder. Arko still reads that folder but no longer writes to it.
    pub older: bool,
}

/// The project folder where earlier versions saved worker profiles.
pub const OLDER_FOLDER: &str = ".agents/profiles";

/// A profile file that couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub file: PathBuf,
    pub reason: String,
}

/// The profiles in one folder.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct List {
    pub entries: Vec<Entry>,
    pub unreadable: Vec<Unreadable>,
}

impl List {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.unreadable.is_empty()
    }

    /// Returns the profile called `name`.
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.profile.name == name)
    }
}

/// Profiles from a project folder or repository root.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub folder: PathBuf,
    pub list: List,
    /// Whether the old `.agents/profiles` folder exists.
    pub older_folder: bool,
}

/// The profiles Settings shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Profiles {
    /// The user's profiles from the `profiles` subfolder of Arko's folder.
    pub user: List,
    /// Projects with profiles.
    pub projects: Vec<Project>,
    /// Git repository roots with profiles. Projects in subfolders read
    /// these profiles after their own. Each root appears once. The list is
    /// empty if Arko is set to skip repository profiles.
    pub repositories: Vec<Project>,
    /// The user's storage preferences for profiles across all projects.
    pub preferences: profiles::Preferences,
}

/// Reads the user's profiles and those of the projects in `folders` without
/// opening a session. Call this off the UI thread because it reads files.
pub fn read(root: &Path, folders: &[PathBuf]) -> Profiles {
    let user = list_of(&profiles::list(&Roots::new(root)), Place::User);
    let mut projects: Vec<Project> = Vec::new();
    let mut repositories: Vec<Project> = Vec::new();
    for folder in folders {
        if projects.iter().any(|project| &project.folder == folder) {
            continue;
        }
        let roots = Roots::new(root).workspace(folder);
        let listed = profiles::list(&roots);
        let list = list_of(&listed, Place::Project);
        if !list.is_empty() {
            projects.push(Project {
                older_folder: folder.join(OLDER_FOLDER).is_dir(),
                folder: folder.clone(),
                list,
            });
        }
        // The repository root is two levels above `.arko/profiles`.
        let repository = roots
            .folder(Place::Repository)
            .and_then(|profiles| profiles.ancestors().nth(2).map(Path::to_path_buf));
        if let Some(top) = repository
            && !repositories.iter().any(|known| known.folder == top)
        {
            let list = list_of(&listed, Place::Repository);
            if !list.is_empty() {
                repositories.push(Project {
                    older_folder: top.join(OLDER_FOLDER).is_dir(),
                    folder: top,
                    list,
                });
            }
        }
    }
    Profiles {
        user,
        projects,
        repositories,
        preferences: profiles::Preferences::load(root),
    }
}

/// Saves the storage preferences for worker profiles across all projects.
/// Arko reads them each time it starts a worker, so changes apply to the
/// next worker.
///
/// Changing whether to keep agent files out of Git also adds or removes
/// Arko's `.gitignore` in the `.arko` folder of `workspace`. The session
/// command does the same for that project.
pub fn set_preferences(
    root: &Path,
    workspace: Option<&Path>,
    preferences: profiles::Preferences,
) -> Result<(), String> {
    match workspace {
        Some(workspace) => preferences.save_in(root, workspace),
        None => preferences.save(root),
    }
}

/// Returns the profiles in `listed` from `place`. A project profile takes
/// precedence over a user profile with the same name, so the user profile
/// can't hide it.
fn list_of(listed: &profiles::Profiles, place: Place) -> List {
    List {
        entries: listed
            .active
            .iter()
            .filter(|found| found.place == place)
            .map(|found| Entry {
                profile: found.profile.clone(),
                file: found.file.clone(),
                note: found.note.clone(),
                older: found.in_older_folder(),
            })
            .collect(),
        unreadable: listed
            .unreadable
            .iter()
            .filter(|problem| problem.place == place)
            .map(|problem| Unreadable {
                file: problem.file.clone(),
                reason: problem.reason.clone(),
            })
            .collect(),
    }
}

/// Checks whether Arko accepts `profile` and returns an error if its name
/// conflicts with another profile. Pass the original name in `replacing`
/// for an edit or `None` for a new profile. Only new or changed names need
/// a `taken` check.
pub fn check(
    profile: &Profile,
    replacing: Option<&str>,
    taken: impl Fn(&str) -> bool,
) -> Result<(), String> {
    profile.check()?;
    if replacing != Some(profile.name.as_str()) && taken(&profile.name) {
        return Err(format!(
            "There is already a profile called {}. Choose another name.",
            profile.name
        ));
    }
    Ok(())
}

/// Saves a user profile for all projects and returns the path to the file.
/// When renaming a profile, pass the old name in `replacing`. The old file
/// is removed only after the new one is written.
///
/// Call this off the UI thread because it reads and writes files.
pub fn save(root: &Path, profile: &Profile, replacing: Option<&str>) -> Result<PathBuf, String> {
    let roots = Roots::new(root);
    // Reserve names even for unreadable files.
    let current = list_of(&profiles::list(&roots), Place::User);
    let taken = |name: &str| {
        current.get(name).is_some()
            || current
                .unreadable
                .iter()
                .any(|problem| problem.file.file_stem().is_some_and(|stem| stem == name))
    };
    check(profile, replacing, taken)?;
    let saved = profiles::save(&roots, Place::User, profile, Author::User)?;
    if let Some(old) = replacing.filter(|old| *old != profile.name) {
        // Report any failure to remove the old file but keep the newly
        // saved profile.
        profiles::delete(&roots, Place::User, old).map_err(|why| {
            format!(
                "Saved {}, but couldn’t remove the profile {old}. {why}",
                profile.name
            )
        })?;
    }
    Ok(saved.file)
}

/// Deletes the user's profile `name` and returns the path to the deleted
/// file.
pub fn delete(root: &Path, name: &str) -> Result<PathBuf, String> {
    profiles::delete(&Roots::new(root), Place::User, name)
}

/// Finds a name for a copy of `name`. Tries `name-copy` first, then
/// `name-copy-2`, `name-copy-3`, and so on until `taken` returns false.
/// Shortens the base name as needed to fit the profile name limit.
pub fn copy_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let fit = |base: &str, suffix: &str| {
        let room = profiles::MAX_NAME.saturating_sub(suffix.chars().count());
        let base: String = base.chars().take(room).collect();
        format!("{}{suffix}", base.trim_end_matches('-'))
    };
    let first = fit(name, "-copy");
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|number| fit(name, &format!("-copy-{number}")))
        .find(|candidate| !taken(candidate))
        .unwrap_or(first)
}

/// Profiles for tests and screenshots.
impl Profiles {
    /// Returns three user profiles and no project profiles.
    pub fn sample(arko: &Path) -> Self {
        let folder = arko.join("profiles");
        let entry = |name: &str,
                     description: &str,
                     model: Option<&str>,
                     effort: Option<arko::Effort>,
                     fast: bool,
                     instructions: &str| {
            let mut profile = Profile::new(name, description);
            profile.model = model.map(str::to_string);
            profile.effort = effort;
            profile.fast = fast;
            profile.instructions = instructions.to_string();
            let note = profile.model_problem();
            Entry {
                file: folder.join(Profile::file_name(name)),
                profile,
                note,
                older: false,
            }
        };
        Profiles {
            user: List {
                entries: vec![
                    entry(
                        "3d-judge",
                        "Judges 3D results against a reference image",
                        Some("sol"),
                        Some(arko::Effort::High),
                        false,
                        "You judge 3D models. Compare the render with the reference image on shape, proportions and materials. Say what is wrong, in order of how much it matters.",
                    ),
                    entry(
                        "quick-reader",
                        "Reads files and answers in a line",
                        Some("haiku"),
                        None,
                        true,
                        "Read what you are asked to and answer in one line.",
                    ),
                    entry("reviewer", "Reviews a diff for bugs", None, None, false, ""),
                ],
                unreadable: Vec::new(),
            },
            projects: Vec::new(),
            repositories: Vec::new(),
            preferences: profiles::Preferences::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, description: &str) -> Profile {
        let mut profile = Profile::new(name, description);
        profile.model = Some("sol".into());
        profile.effort = Some(arko::Effort::High);
        profile.instructions = "Judge the render.\nBe brief.".into();
        profile
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Arko's reader finds every field in a profile saved through Settings.
    /// User and project profiles come from separate folders.
    #[test]
    fn a_saved_profile_is_the_file_arko_reads() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("arko");
        let project = temp.path().join("project");
        let mut judge = profile("3d-judge", "Judges 3D results");
        judge.fast = true;
        judge.cache = Some(profiles::Cache::OneHour);
        let file = save(&root, &judge, None).unwrap();
        assert_eq!(file, root.join("profiles/3d-judge.md"));
        let listed = read(&root, std::slice::from_ref(&project));
        assert_eq!(listed.user.entries.len(), 1);
        let entry = &listed.user.entries[0];
        assert_eq!(entry.profile, judge);
        assert_eq!(entry.file, file);
        assert_eq!(entry.note, None);
        assert!(listed.projects.is_empty());
        // Project profiles appear separately from the user's profiles.
        write(
            &project.join(".agents/profiles/lint.md"),
            "---\ndescription: Runs the linter\nmodel: haiku\n---\nRun it.",
        );
        write(
            &project.join(".agents/profiles/broken.md"),
            "no front matter",
        );
        let listed = read(&root, &[project.clone(), project.clone()]);
        assert_eq!(listed.user.entries.len(), 1);
        assert_eq!(listed.projects.len(), 1, "a folder listed twice shows once");
        let theirs = &listed.projects[0];
        assert_eq!(theirs.folder, project);
        assert_eq!(theirs.list.entries[0].profile.name, "lint");
        assert_eq!(theirs.list.unreadable.len(), 1);
        assert!(theirs.list.unreadable[0].file.ends_with("broken.md"));
    }

    /// Arko reads project profiles from `.arko/profiles` and the older
    /// `.agents/profiles`. Profiles from the older folder are marked.
    #[test]
    fn a_projects_older_profiles_folder_is_read_and_named() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("arko");
        let project = temp.path().join("project");
        write(
            &project.join(".arko/profiles/docs.md"),
            "---\ndescription: Writes the docs\n---\nWrite.",
        );
        let listed = read(&root, std::slice::from_ref(&project));
        assert!(!listed.projects[0].older_folder);
        write(
            &project.join(".agents/profiles/lint.md"),
            "---\ndescription: Runs the linter\n---\nRun it.",
        );
        let listed = read(&root, std::slice::from_ref(&project));
        let theirs = &listed.projects[0];
        assert!(theirs.older_folder);
        let entries: Vec<(&str, bool)> = theirs
            .list
            .entries
            .iter()
            .map(|entry| (entry.profile.name.as_str(), entry.older))
            .collect();
        assert_eq!(entries, [("docs", false), ("lint", true)]);
    }

    /// Profiles from a repository root appear once even if several recent
    /// projects share that root. Disabling repository profiles hides them.
    /// The saved preferences survive a reload.
    #[test]
    fn a_repositorys_profiles_list_once_and_follow_the_choice() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("arko");
        let repository = temp.path().join("repo");
        std::fs::create_dir_all(repository.join(".git")).unwrap();
        write(
            &repository.join(".agents/profiles/lint.md"),
            "---\ndescription: Runs the linter\n---\nRun it.",
        );
        let (app, docs) = (repository.join("app"), repository.join("docs"));
        let listed = read(&root, &[app.clone(), docs]);
        assert!(listed.projects.is_empty());
        assert_eq!(listed.repositories.len(), 1);
        assert_eq!(listed.repositories[0].folder, repository);
        assert_eq!(listed.repositories[0].list.entries[0].profile.name, "lint");
        assert_eq!(listed.preferences, profiles::Preferences::default());
        let off = profiles::Preferences {
            keep_out_of_git: false,
            repo_root: false,
        };
        set_preferences(&root, None, off).unwrap();
        let listed = read(&root, &[app]);
        assert!(listed.repositories.is_empty());
        assert_eq!(listed.preferences, off);
    }

    #[test]
    fn a_profile_arko_wouldnt_take_is_refused_with_its_reason() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let bad = profile("Bad Name", "x");
        let why = save(root, &bad, None).unwrap_err();
        assert!(why.contains("isn't a profile name"), "{why}");
        let mut long = profile("long", "x");
        long.instructions = "a".repeat(profiles::MAX_INSTRUCTIONS + 1);
        let why = save(root, &long, None).unwrap_err();
        assert!(why.contains("the limit is 4,000"), "{why}");
        let mut effort = profile("effort", "x");
        effort.model = Some("gemini".into());
        effort.effort = Some(arko::Effort::Max);
        assert!(save(root, &effort, None).unwrap_err().contains("takes"));
        assert!(!root.join("profiles").exists(), "nothing was written");
    }

    /// A new profile can't overwrite an existing profile. Renaming a profile
    /// moves its file.
    #[test]
    fn names_are_kept_apart_and_a_rename_moves_the_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        save(root, &profile("one", "First"), None).unwrap();
        save(root, &profile("two", "Second"), None).unwrap();
        let why = save(root, &profile("one", "Again"), None).unwrap_err();
        assert!(why.contains("already a profile called one"), "{why}");
        // An edit can keep the original name.
        save(root, &profile("one", "First, edited"), Some("one")).unwrap();
        // Renaming fails if the new name is taken. Otherwise it moves the
        // file.
        let why = save(root, &profile("two", "Renamed"), Some("one")).unwrap_err();
        assert!(why.contains("already a profile called two"), "{why}");
        save(root, &profile("three", "First, renamed"), Some("one")).unwrap();
        let listed = read(root, &[]);
        let names: Vec<&str> = listed
            .user
            .entries
            .iter()
            .map(|entry| entry.profile.name.as_str())
            .collect();
        assert_eq!(names, ["three", "two"]);
        assert!(!root.join("profiles/one.md").exists());
        // Unreadable files also reserve their names.
        write(&root.join("profiles/torn.md"), "no front matter");
        let why = save(root, &profile("torn", "Mine"), None).unwrap_err();
        assert!(why.contains("already a profile called torn"), "{why}");
        assert_eq!(
            std::fs::read_to_string(root.join("profiles/torn.md")).unwrap(),
            "no front matter"
        );
    }

    /// Saving a profile as the user removes the agent attribution and
    /// preserves keys this version doesn't recognize.
    #[test]
    fn editing_a_profile_keeps_what_the_form_doesnt_show() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write(
            &root.join("profiles/scout.md"),
            "---\ndescription: Looks around\nmade_by: agent\nisolated: true\nnested: true\n---\nLook.",
        );
        let listed = read(root, &[]);
        let mut scout = listed.user.entries[0].profile.clone();
        assert!(scout.made_by_agent());
        scout.description = "Looks around quickly".into();
        save(root, &scout, Some("scout")).unwrap();
        let text = std::fs::read_to_string(root.join("profiles/scout.md")).unwrap();
        assert!(text.contains("description: Looks around quickly"), "{text}");
        assert!(text.contains("isolated: true"), "{text}");
        assert!(text.contains("nested: true"), "{text}");
        assert!(!text.contains("made_by"), "{text}");
    }

    #[test]
    fn a_profile_is_deleted_with_its_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        save(root, &profile("one", "First"), None).unwrap();
        let file = delete(root, "one").unwrap();
        assert_eq!(file, root.join("profiles/one.md"));
        assert!(read(root, &[]).user.is_empty());
        let why = delete(root, "one").unwrap_err();
        assert!(why.contains("There is no profile `one`"), "{why}");
    }

    #[test]
    fn a_copy_gets_a_name_no_profile_has() {
        let taken = |names: &'static [&'static str]| move |name: &str| names.contains(&name);
        assert_eq!(copy_name("reviewer", taken(&[])), "reviewer-copy");
        assert_eq!(
            copy_name("reviewer", taken(&["reviewer-copy"])),
            "reviewer-copy-2"
        );
        assert_eq!(
            copy_name("reviewer", taken(&["reviewer-copy", "reviewer-copy-2"])),
            "reviewer-copy-3"
        );
        let long = "a".repeat(40);
        let copy = copy_name(&long, taken(&[]));
        assert!(copy.chars().count() <= profiles::MAX_NAME, "{copy}");
        assert!(copy.ends_with("-copy"));
        assert!(profiles::check_name(&copy).is_ok());
    }
}
