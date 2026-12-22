// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Carrying out a publish plan (#1448 S4d).
// ========================================
//
// Takes the plan the pure planner made (`plan.rs`) and moves the finished
// files from the run folder into the library, one step at a time, through the
// shared library's own publishing code (`publish_one`, `replace_and_hold`).
// After every step the run record (`journal.rs`) says how far it got, so a
// stop at any point is carried on from the next step, and a step that was
// already finished is recognised and not done twice.
//
// NOT CALLED by the live download path yet: the download route still writes
// straight into the library (`RunFolder::resolve` is always in place), see
// decision D-155. Tested on temporary folders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use meedya_core::metadata::publish as pubs;

use super::journal::{RunJournal, RunState};
use super::plan::{PublishPlan, Step};
use crate::services::held_files::{HoldWhere, WriteStore};

/// What a finished (or stopped) run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Staged path → the name the file really got (numbered names included).
    pub renamed: Vec<(PathBuf, PathBuf)>,
    /// Plain-English lines for things left where they were.
    pub left: Vec<String>,
}

/// What the executor needs.
pub struct Publisher<'a> {
    pub store: &'a WriteStore,
    pub hold: &'a HoldWhere,
    /// Files that passed their check, by staged path. Only these may replace
    /// a library file; anything else is left in the run folder.
    pub passed: &'a HashMap<PathBuf, bool>,
    /// Where the run records live.
    pub journal_dir: &'a Path,
}

fn settings<'a>(
    p: &'a Publisher<'a>,
    hold_place: &'a pubs::HoldPlaceFn<'a>,
    overwrite: bool,
) -> pubs::PublishSettings<'a> {
    let mut s = pubs::PublishSettings::default();
    s.journal = Some(p.store);
    s.overwrite = overwrite;
    s.hold_place = Some(hold_place);
    s
}

impl Publisher<'_> {
    /// Carries on from where `journal` says, to the end. Returns what
    /// happened; an `Err` is a real failure (the record keeps its place, so
    /// the next start carries on from the same step).
    ///
    /// # Errors
    ///
    /// A plain message when a step cannot be done or the record cannot be
    /// saved.
    pub fn run(&self, journal: &mut RunJournal, plan: &PublishPlan) -> Result<Outcome, String> {
        let start = match &journal.state {
            RunState::Publishing { done, .. } => *done,
            RunState::ReadyToPublish { .. } => 0,
            _ => return Ok(Outcome::default()),
        };
        let place = self.hold.as_core();
        let hold_place = move |_: &Path| Some(place.clone());
        // A resumed run also reports the names given before it stopped, which
        // the record kept in `finals` (#1626 item 9).
        let mut out = Outcome {
            renamed: journal.finals.clone(),
            ..Outcome::default()
        };
        for (i, step) in plan.steps.iter().enumerate().skip(start) {
            let before = out.renamed.len();
            self.one_step(journal, step, &hold_place, &mut out)?;
            // Write down the name each file really got, so a resume never
            // has to guess.
            journal.finals.extend(out.renamed[before..].iter().cloned());
            journal.state = RunState::Publishing {
                plan: plan.clone(),
                done: i + 1,
            };
            journal.save(self.journal_dir)?;
        }
        journal.state = RunState::Published;
        journal.save(self.journal_dir)?;
        // The run folder goes only if nothing is left in it.
        let _ = remove_empty_tree(&journal.staging_dir);
        Ok(out)
    }

    fn one_step(
        &self,
        journal: &RunJournal,
        step: &Step,
        hold_place: &pubs::HoldPlaceFn<'_>,
        out: &mut Outcome,
    ) -> Result<(), String> {
        let stage = |p: &Path| journal.staging_dir.join(p);
        let lib = |p: &Path| journal.library_root.join(p);
        match step {
            Step::Publish { from, to } | Step::PublishBeside { from, to, .. } => {
                let (src, dst) = (stage(from), lib(to));
                if !src.exists() {
                    // Stopped after this file moved: take the name the record
                    // says it got, and check that file is there. A numbered
                    // name that nothing recorded is not assumed to be ours.
                    match journal.finals.iter().find(|(f, _)| f == from) {
                        Some((_, got)) if lib(got).exists() => {
                            out.renamed.push((from.clone(), got.clone()));
                        }
                        Some((_, got)) => out.left.push(format!(
                            "{} was moved into your library as {}, but that file is not there now.",
                            from.display(),
                            got.display()
                        )),
                        None if matches!(step, Step::Publish { .. }) && dst.exists() => {
                            out.renamed.push((from.clone(), to.clone()));
                        }
                        None => out.left.push(format!(
                            "{} may already be in your library, but under which number was not recorded, so it was not counted.",
                            from.display()
                        )),
                    }
                    return Ok(());
                }
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("Could not make a folder in the library: {e}"))?;
                }
                let done = pubs::publish_one(&src, &dst, &settings(self, hold_place, false))
                    .map_err(|e| e.to_string())?;
                if done.copied_across_drives {
                    let _ = std::fs::remove_file(&src);
                }
                let got = done
                    .final_name
                    .strip_prefix(&journal.library_root)
                    .map_or_else(|_| done.final_name.clone(), Path::to_path_buf);
                out.renamed.push((from.clone(), got));
            }
            Step::ReplaceAndHold { from, to, .. } => {
                let (src, dst) = (stage(from), lib(to));
                if !src.exists() {
                    if dst.exists() {
                        out.renamed.push((from.clone(), to.clone()));
                    }
                    return Ok(());
                }
                let verdict = if self.passed.get(from).copied().unwrap_or(false) {
                    pubs::Verdict::Passed
                } else {
                    pubs::Verdict::NotFullyChecked {
                        reason: "not checked in this run".into(),
                    }
                };
                match pubs::replace_and_hold(
                    &src,
                    &dst,
                    &verdict,
                    &meedya_core::metadata::SaveSettings::default(),
                    &settings(self, hold_place, true),
                ) {
                    Ok(done) => {
                        let _ = std::fs::remove_file(&src);
                        out.renamed.push((from.clone(), done.final_name.strip_prefix(&journal.library_root).map_or_else(|_| done.final_name.clone(), Path::to_path_buf)));
                    }
                    Err(
                        e @ (pubs::HoldError::NotChecked
                        | pubs::HoldError::OverwriteOff
                        | pubs::HoldError::NoHoldPlace { .. }
                        | pubs::HoldError::CloudOnly { .. }),
                    ) => out.left.push(format!(
                        "A newer copy of {} was left in the working folder, and the one in your library was not changed: {e}.",
                        to.display()
                    )),
                    Err(e) => return Err(e.to_string()),
                }
            }
            Step::Discard {
                from,
                existing,
                why,
            } => {
                let src = stage(from);
                if !src.exists() {
                    return Ok(());
                }
                // Looked at again just now: the library's copy must still be
                // there, and for a true duplicate it must still be the same
                // bytes.
                let there = existing.as_ref().is_some_and(|e| {
                    let lib_file = lib(e);
                    if !lib_file.is_file() {
                        return false;
                    }
                    match why {
                        super::plan::DiscardWhy::TrueDuplicate => same_bytes(&src, &lib_file),
                        super::plan::DiscardWhy::AlreadyThere => {
                            lib_file.metadata().is_ok_and(|m| m.len() > 0)
                        }
                    }
                });
                if there {
                    std::fs::remove_file(&src)
                        .map_err(|e| format!("Could not remove a working file: {e}"))?;
                } else {
                    out.left.push(format!(
                        "{} was left in the working folder, because the copy it matched is no longer in your library.",
                        from.display()
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Whether two files hold the same bytes.
fn same_bytes(a: &Path, b: &Path) -> bool {
    match (a.metadata(), b.metadata()) {
        (Ok(x), Ok(y)) if x.len() == y.len() => {
            matches!((std::fs::read(a), std::fs::read(b)), (Ok(p), Ok(q)) if p == q)
        }
        _ => false,
    }
}

/// Removes `dir` and the empty folders inside it, never a file.
fn remove_empty_tree(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        if p.is_dir() {
            remove_empty_tree(&p)?;
        }
    }
    std::fs::remove_dir(dir)
}

#[cfg(test)]
mod tests;
