//! The splice half: lowering a resolved file into the arena, the
//! synthetic shims, and feature-unit materialization.

use super::*;

impl Loader {
    /// The resolve-and-splice core shared by `require`/`require_relative`/
    /// `load` and eager top-level `autoload`: given an already-extracted
    /// literal `feature` and the resolution flavor `name`, short-circuit a
    /// built-in feature, resolve the file, dedup, and splice it into the
    /// arena.
    pub(super) fn splice_feature(
        &mut self,
        hir: &mut Hir,
        feature: &str,
        name: &str,
        dir: Option<&Path>,
        file_idx: Option<usize>,
        current_box: u32,
    ) -> PResult<Vec<NodeId>> {
        // Conformance-harness support (mspec_lite): ruby/spec files
        // `require_relative '../spec_helper'`, which pulls in the real `mspec`
        // framework zeo can't compile. Under `ZEO_MSPEC_STUBS` (set only
        // by the rubyspec conformance suite), such a require is a no-op -- the
        // driver's own `require_relative <mspec_lite>` supplies the DSL. Off by
        // default, so ordinary compiles are unaffected.
        if is_mspec_stub_feature(feature) {
            return Ok(Vec::new());
        }

        // Gem attribution: a `require` resolved out of a
        // package's roots belongs to that package; `require_relative`/
        // `load` INHERIT the requiring file's package (a package's internal
        // files are part of the package, however they're reached).
        let inherited = file_idx.and_then(|i| hir.loader.loaded_files[i].package.clone());
        let (path, package) = match name {
            // CRuby's `search_required` ORDER, and it is the inverse of the
            // obvious one: every load-path root is tried for `<feature>.rb`
            // BEFORE the statically-linked-extension table is consulted
            // (`load.c:1159-1181`; `rb_find_file_ext` loops extension-outer,
            // path-inner, `file.c:7173`). This is what lets a gem have a Ruby
            // HALF sitting on top of a native half: `require "strscan"` finds
            // `crates/zeo-rt/ext/strscan/lib/strscan.rb`, and that file pulls its native
            // half in with `require "strscan.so"` -- CRuby's loader idiom,
            // exactly as `ext/digest/lib/digest.rb` does.
            //
            // Short-circuiting builtin features first (the previous order)
            // made a Ruby half unreachable: the require returned before any
            // filesystem search could find it.
            "require" => match self.resolve_require(feature)? {
                Some(found) => found,
                // Not on disk. A synthesized stdlib shim built into zeo (e.g.
                // `rbconfig`, which real Ruby generates at build time), then a
                // statically linked extension?
                None => {
                    if let Some(spliced) = self.splice_synthetic_shim(hir, feature, current_box)? {
                        return Ok(spliced);
                    }
                    return self.activate_static_ext(hir, feature);
                }
            },
            "require_relative" => (resolve_require_relative(feature, dir)?, inherited),
            _ => (self.resolve_load(feature, dir)?, inherited),
        };
        // Disclosure: a plain `require` of a real library (not the
        // internal `.so` loader idiom, not `require_relative`/`load` of an
        // owned file) records HOW it was satisfied -- out of a bundled gem's
        // roots (`package: Some`) or off a `-I` stdlib root (`package: None`).
        // Deduped by name in `record_gem`, so a re-require is a no-op.
        if name == "require" && !is_native_feature(feature) {
            let by = match &package {
                Some(_) => crate::gems::report::SatisfiedBy::BundledGem {
                    path: display_path(&path),
                },
                None => crate::gems::report::SatisfiedBy::StdlibRoot {
                    path: display_path(&path),
                },
            };
            self.record_gem(crate::gems::report::GemRecord {
                name: feature.to_string(),
                by,
            });
        }

        let canonical = path
            .canonicalize()
            .map_err(|e| format!("resolving {}: {e}", path.display()))?;

        // A rubygems-/bundler-vendored copy of a library zeo already provides
        // natively is redirected to zeo's own shim rather than lowered from the
        // vendored source. `vendor/securerandom` is a verbatim copy of the
        // securerandom gem whose load-time entropy probe (a `class << self`
        // begin/rescue installing one of two `gen_random` aliases) zeo can't
        // express -- and zeo ships securerandom natively anyway. See
        // `shims/gem_securerandom.rb`.
        if let Some(shim) = vendored_shim_feature(&canonical)
            && let Some(spliced) = self.splice_synthetic_shim(hir, shim, current_box)?
        {
            return Ok(spliced);
        }

        if name != "load" {
            // Insert BEFORE lowering (CRuby's loading-table rule): a
            // circular require splices nothing and continues, in exactly
            // Ruby's execution order. Keyed per BOX: the same
            // file `box.require`d into two boxes re-executes in each --
            // real Ruby's per-box loaded-features tables.
            if !self.required.insert((current_box, canonical.clone())) {
                return Ok(Vec::new());
            }
        }
        // A feature zeo also carries NATIVELY (`tmpdir`, whose `Dir.mktmpdir`
        // is a gated row) arms its gate HERE, at the require's own position,
        // while the file on disk goes on supplying everything else.
        let gate = (name == "require" && crate::lower::features::is_builtin_feature(feature))
            .then(|| crate::lower::features::canonical_ext_feature(feature).to_string());
        self.splice_file(hir, &canonical, file_idx, package, current_box, gate)
    }

    /// Splices `PRELOADED_FEATURES` ahead of the main file. A later explicit
    /// `require` of one then answers false, exactly as in CRuby.
    pub(super) fn preload_ambient_features(&mut self, hir: &mut Hir) -> PResult<Vec<NodeId>> {
        let mut out = Vec::new();
        for feature in PRELOADED_FEATURES {
            if let Some(spliced) = self.splice_synthetic_shim(hir, feature, 0)? {
                out.extend(spliced);
            }
        }
        Ok(out)
    }

    /// A `require` that found nothing on disk MAY be one of the stdlib features
    /// zeo synthesizes in-tree (currently just `rbconfig`, which real Ruby
    /// generates at build time). Splice the embedded shim source, deduped per
    /// box like any other require. Returns `None` when `feature` names no shim,
    /// so the caller falls through to the static-ext table.
    fn splice_synthetic_shim(
        &mut self,
        hir: &mut Hir,
        feature: &str,
        box_id: u32,
    ) -> PResult<Option<Vec<NodeId>>> {
        let Some(source) = synthetic_shim_source(feature) else {
            return Ok(None);
        };
        // A PACKAGE never carries a shim copy: the host always does (see
        // `wants_ambient_rbconfig`), and a copy in every artifact makes any
        // two-package merge collide on the shim's own methods. The require
        // stays whatever the fold made of it, and the package's constant
        // reads resolve at run time against the host's copy.
        if hir.pkg_build.is_some() {
            return Ok(Some(Vec::new()));
        }
        // A virtual path (no file on disk) standing in for `__FILE__`/provenance.
        let canonical = PathBuf::from(format!("<zeo-shim>/{feature}.rb"));
        // Inside the unit sweep, EVERY requiring unit carries its own copy of
        // the shim body rather than deduping to the first: which unit runs
        // first (if at all) is a runtime fact, and a shim is zeo-authored,
        // self-contained, and idempotent to re-run -- the cheap way to keep
        // `require "rbconfig"` meaning "RbConfig is defined after this line"
        // in whichever unit executes it.
        if !self.required.insert((box_id, canonical.clone())) && !self.in_unit_sweep {
            return Ok(Some(Vec::new()));
        }
        self.record_gem(crate::gems::report::GemRecord {
            name: feature.to_string(),
            by: crate::gems::report::SatisfiedBy::BuiltinExt {
                feature: feature.to_string(),
            },
        });
        let file = LoadedFile {
            canonical,
            required_from: None,
            package: None,
            box_id,
            is_unit: false,
        };
        Ok(Some(self.splice_source(hir, file, source.into(), None)?))
    }

    /// Compiles in every `.rb` under the demanded load paths as a UNIT (see
    /// `LoaderState::feature_units`), skipping the files already spliced.
    ///
    /// The demand comes from a file that computes a `require`/`autoload`
    /// target: zeo cannot know which string it will build, so the honest
    /// answer is to compile in everything that string could name -- which is
    /// exactly its load path, and exactly what CRuby would have searched. The
    /// walk is bounded to the DEMANDING package's own roots, so a gem that
    /// resolves its own targets dynamically pays for itself and nothing else.
    pub(super) fn materialize_units(&mut self, hir: &mut Hir) -> PResult<()> {
        self.in_unit_sweep = true;
        let result = self.materialize_units_inner(hir);
        self.in_unit_sweep = false;
        result
    }

    /// Reorders the feature units so a unit a require DEMANDS precedes
    /// the unit that demands it -- CRuby runs the demanded file inside
    /// the demanding one's `require`, and the analyze walk mirrors that.
    /// rss's package build is the shape: maker/1.0.rb requires
    /// maker/base.rb before its classes subclass base's, but discovery
    /// put base's unit AFTER 1.0's and every cross-file superclass
    /// resolved to nothing. Discovery order breaks ties, and a require
    /// cycle keeps it.
    pub(super) fn sort_units_by_demand(&mut self, hir: &mut Hir) {
        let n = hir.loader.feature_units.len();
        if n < 2 || self.unit_canonicals.len() != n {
            return;
        }
        let index_of: std::collections::HashMap<&Path, usize> = self
            .unit_canonicals
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_path(), i))
            .collect();
        let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (from, to) in &self.unit_edges {
            let f = from.canonicalize().unwrap_or_else(|_| from.clone());
            let t = to.canonicalize().unwrap_or_else(|_| to.clone());
            if let (Some(&fi), Some(&ti)) = (index_of.get(f.as_path()), index_of.get(t.as_path()))
                && fi != ti
            {
                deps[fi].push(ti);
            }
        }
        let mut emitted = vec![false; n];
        let mut order: Vec<usize> = Vec::with_capacity(n);
        while order.len() < n {
            let next = (0..n)
                .find(|&i| !emitted[i] && deps[i].iter().all(|&d| emitted[d]))
                // A cycle: take the earliest remaining, which is exactly
                // the order the demands were discovered in.
                .or_else(|| (0..n).find(|&i| !emitted[i]))
                .expect("a unit remains until the loop ends");
            emitted[next] = true;
            order.push(next);
        }
        if order.iter().enumerate().all(|(at, &was)| at == was) {
            return;
        }
        let mut old: Vec<Option<crate::hir::FeatureUnit>> =
            std::mem::take(&mut hir.loader.feature_units)
                .into_iter()
                .map(Some)
                .collect();
        hir.loader.feature_units = order
            .iter()
            .map(|&i| old[i].take().expect("each unit moves exactly once"))
            .collect();
    }

    fn materialize_units_inner(&mut self, hir: &mut Hir) -> PResult<()> {
        // Single-file demands first: a conditional require names exactly one
        // target, and registering it under the feature AS REQUIRED is what
        // lets the runtime call find it.
        //
        // GROUPED BY FILE, because one file can be demanded under more than
        // one spelling: rack writes `autoload :MediaType, "rack/media_type"`
        // and a guarded `require_relative "../lib/rack/media_type"` for the
        // same file. Splicing whichever demand the set yielded first and
        // dropping the rest lost the other spelling -- and when the one lost
        // was the autoload's, the read that should have run the unit found no
        // unit under that name. The class was still there (a unit's classes
        // register at startup) and its body's constants were not, so
        // `Rack::MediaType.type` raised `uninitialized constant
        // SPLIT_PATTERN`.
        let mut grouped: Vec<(PathBuf, Option<String>, Vec<String>)> = Vec::new();
        for (package, path, feature) in std::mem::take(&mut hir.loader.single_unit_demand) {
            let Ok(canonical) = path.canonicalize() else {
                continue;
            };
            match grouped.iter_mut().find(|(p, _, _)| p == &canonical) {
                Some((_, pkg, features)) => {
                    // A package attribution decides which roots the file's
                    // own requires resolve against, so a named one outranks
                    // the `None` a `require_relative` from outside any
                    // package carries.
                    if pkg.is_none() {
                        *pkg = package;
                    }
                    if !features.contains(&feature) {
                        features.push(feature);
                    }
                }
                None => grouped.push((canonical, package, vec![feature])),
            }
        }
        for (canonical, package, mut features) in grouped {
            // A unit an EARLIER round already made: this round's spellings
            // join it rather than being dropped.
            if let Some(idx) = self.single_units.get(&canonical) {
                let unit = &mut hir.loader.feature_units[*idx];
                let fresh: Vec<String> = features
                    .into_iter()
                    .filter(|f| f != &unit.feature && !unit.aliases.contains(f))
                    .collect();
                unit.aliases.extend(fresh);
                continue;
            }
            if !self.required.insert((0, canonical.clone())) {
                continue; // already spliced: it runs at its own position
            }
            // The unit's absolute spelling must MATCH the frame file a
            // run-time `require_relative` absolutizes against, so a package
            // build derives both from the same respelled root.
            let absolute = hir
                .pkg_build
                .as_ref()
                .and_then(|pb| pb.respell(&canonical))
                .unwrap_or_else(|| canonical.clone())
                .with_extension("")
                .to_string_lossy()
                .into_owned();
            // A single-file unit has NOT run when the program starts, so
            // every constant its body assigns is undefined until something
            // loads it -- whatever spelling reaches it. `defined?` and every
            // constant fold ask the run time for these names.
            let before: std::collections::BTreeSet<String> =
                hir.const_write_names().cloned().collect();
            match self.splice_file(hir, &canonical, None, package.clone(), 0, None) {
                Ok(body) => {
                    let fresh = fresh_unit_consts(hir, &before);
                    hir.loader.unrun_unit_consts.extend(fresh.iter().cloned());
                    for lf in hir
                        .loader
                        .loaded_files
                        .iter_mut()
                        .filter(|lf| lf.canonical == canonical)
                    {
                        lf.is_unit = true;
                    }
                    self.single_units
                        .insert(canonical.clone(), hir.loader.feature_units.len());
                    self.unit_canonicals.push(canonical);
                    let feature = features.remove(0);
                    hir.loader.feature_units.push(crate::hir::FeatureUnit {
                        feature,
                        aliases: features,
                        absolute,
                        body,
                    })
                }
                Err(e) => hir.loader.declined_units.push((
                    features.remove(0),
                    absolute,
                    e.message().to_string(),
                )),
            }
        }
        for (package, dir) in std::mem::take(&mut hir.loader.unit_demand) {
            let roots: Vec<PathBuf> = match &package {
                // No package: the `-I` roots the program was given, plus the
                // demanding file's own directory -- what a `__dir__`-relative
                // target names.
                None => {
                    let mut r = self.roots.clone();
                    if dir.is_dir() {
                        r.push(dir.clone());
                    }
                    r
                }
                Some(name) => match self.packages.iter().find(|g| &g.name == name) {
                    Some(g) => g.roots.clone(),
                    None => continue,
                },
            };
            for root in roots {
                tracing::debug!(?package, ?root, "unit sweep root");
                let mut files = Vec::new();
                collect_rb_files(&root, &mut files);
                files.sort();
                // A sweep lowers by file name, so a class can be reopened before
                // its definition is seen, and that before the `remove_const`.
                let sources: Vec<String> =
                    files.iter().filter_map(|f| read_source(f).ok()).collect();
                hir.note_removed_consts_of_sweep(&sources);
                for path in files {
                    let Ok(canonical) = path.canonicalize() else {
                        continue;
                    };
                    if !self.required.insert((0, canonical.clone())) {
                        continue; // already spliced: it runs at its own position
                    }
                    let Some(feature) = feature_name_under(&root, &path) else {
                        continue;
                    };
                    let absolute = canonical.with_extension("").to_string_lossy().into_owned();
                    // Same constant bookkeeping as the single-file arm above,
                    // and for the same reason: a unit's constants do not exist
                    // until it runs. Only that arm recorded them, so a file
                    // reached by a DIRECTORY sweep left every constant it
                    // assigns foldable -- and `defined?` folded them to false,
                    // answering nil where the read beside it answered a value.
                    let before: std::collections::BTreeSet<String> =
                        hir.const_write_names().cloned().collect();
                    match self.splice_file(hir, &canonical, None, package.clone(), 0, None) {
                        Ok(body) => {
                            let fresh = fresh_unit_consts(hir, &before);
                            hir.loader.unrun_unit_consts.extend(fresh);
                            // The file was lowered through the splice path,
                            // but it RUNS only when required -- mark it so
                            // `$LOADED_FEATURES` is not seeded with it.
                            for lf in hir
                                .loader
                                .loaded_files
                                .iter_mut()
                                .filter(|lf| lf.canonical == canonical)
                            {
                                lf.is_unit = true;
                            }
                            // Joined to `single_units` too, so a spelling that
                            // arrives in a LATER round merges as an alias
                            // (`:223-231`) instead of hitting the `required`
                            // dedup above and being dropped.
                            self.single_units
                                .insert(canonical.clone(), hir.loader.feature_units.len());
                            self.unit_canonicals.push(canonical.clone());
                            hir.loader.feature_units.push(crate::hir::FeatureUnit {
                                feature,
                                aliases: Vec::new(),
                                absolute,
                                body,
                            })
                        }
                        // Never reached by a require -> never observed. Reached
                        // by one -> a LoadError naming the gap, at the require.
                        Err(e) => hir.loader.declined_units.push((
                            feature,
                            absolute,
                            e.message().to_string(),
                        )),
                    }
                }
            }
        }
        Ok(())
    }

    /// Parses and lowers one resolved file into the arena, recording its
    /// provenance -- one `LoadedFile` per SPLICE INSTANCE (see
    /// `LoaderState::loaded_files`' docs for why instance, not canonical file, is
    /// the unit).
    fn splice_file(
        &mut self,
        hir: &mut Hir,
        canonical: &Path,
        required_from: Option<usize>,
        package: Option<String>,
        box_id: u32,
        gate: Option<String>,
    ) -> PResult<Vec<NodeId>> {
        if self.splicing.iter().any(|p| p == canonical) {
            return Err(format!(
                "`load` cycle detected: {} is already being loaded (real Ruby would recurse forever at runtime; this compiler rejects it at compile time instead)",
                canonical.display()
            ).into());
        }
        let source: std::sync::Arc<str> = read_source(canonical)?.into();
        let file = LoadedFile {
            canonical: canonical.to_path_buf(),
            required_from,
            package,
            box_id,
            is_unit: false,
        };
        self.splice_source(hir, file, source, gate)
    }

    /// The lowering half of [`Self::splice_file`], over already-read `source`.
    /// Split out so a SYNTHESIZED feature (an embedded shim like `rbconfig`,
    /// which has no file on disk) can splice through the same path, under a
    /// virtual `file.canonical` name that stands in for `__FILE__`/provenance.
    ///
    /// `source` is shared rather than owned: `ruby_prism` borrows it for as
    /// long as the lowering below reads the parse tree, so handing `add_file`
    /// an owned `String` meant copying every byte of every Ruby file the
    /// loader touched.
    fn splice_source(
        &mut self,
        hir: &mut Hir,
        file: LoadedFile,
        source: std::sync::Arc<str>,
        gate: Option<String>,
    ) -> PResult<Vec<NodeId>> {
        let canonical = &file.canonical.clone();
        let box_id = file.box_id;
        let idx = hir.loader.loaded_files.len();
        hir.loader.loaded_files.push(file);
        hir.note_removed_consts(&source);
        let result = ruby_prism::parse(source.as_bytes());
        if let Some(err) = result.errors().next() {
            return Err(LowerError::syntax(format!(
                "{}: parse error: {}",
                canonical.display(),
                err.message()
            )));
        }
        let program = result
            .node()
            .as_program_node()
            .ok_or_else(|| format!("{}: expected a top-level ProgramNode", canonical.display()))?;
        // A VENDORED gem's warnings are not the user's to act on, and zeo's
        // vendored copy may not even be the one CRuby would have parsed --
        // so only files outside a package report.
        if hir.loader.loaded_files[idx].package.is_none() {
            collect_parse_warnings(hir, &result, &canonical.display().to_string(), 0, false);
        }
        self.splicing.push(canonical.to_path_buf());
        // A PACKAGE build respells its own source paths against a virtual
        // root, so the artifact carries no build-directory spelling and
        // two checkouts byte-compare. The spelled path feeds every
        // downstream consumer -- `__FILE__`, the frame file,
        // `$LOADED_FEATURES`, meta rows -- while `canonical` keeps naming
        // the REAL file for reads, errors and cache rows.
        let spelled: std::path::PathBuf = hir
            .pkg_build
            .as_ref()
            .and_then(|pb| pb.respell(canonical))
            .unwrap_or_else(|| canonical.to_path_buf());
        // A required file's `__FILE__` is ITSELF, not whoever required it.
        // Popped by the guard's Drop, so the parent's own statements after
        // the splice see their own path again.
        let _file = SourceFileFrame::push(Some(&spelled), 0);
        let file_id = hir.add_file(
            spelled.display().to_string(),
            std::sync::Arc::clone(&source),
        );
        if spelled != *canonical {
            hir.files[file_id.0 as usize].real_path = Some(canonical.display().to_string());
        }
        let prev_file = hir.lowering_file.replace(file_id);
        // `loaded_files` and `files` are indexed independently (splice
        // instances vs. span provenance), so the owning package rides
        // alongside rather than being looked up from `lowering_file`.
        let prev_package = std::mem::replace(
            &mut hir.lowering_package,
            hir.loader.loaded_files[idx].package.clone(),
        );
        let prev_dir = std::mem::replace(
            &mut hir.lowering_dir,
            canonical.parent().map(Path::to_path_buf),
        );
        let statements = self
            .lower_file_statements(
                hir,
                &result,
                program.statements().body(),
                canonical.parent(),
                Some(idx),
                // Loading-box propagation (CRuby's frame-flag walk, as a
                // compile-time parameter): plain `require`s inside a
                // box-required subtree stay in that box.
                box_id,
            )
            .map_err(|e| {
                if e.message().starts_with(&canonical.display().to_string()) {
                    e // already prefixed by a nested splice
                } else {
                    // Prefix the message; the KIND and the span (pointing
                    // into the spliced file) ride along untouched.
                    LowerError {
                        message: format!("{}: {e}", canonical.display()),
                        ..e
                    }
                }
            });
        hir.lowering_file = prev_file;
        hir.lowering_package = prev_package;
        hir.lowering_dir = prev_dir;
        let mut statements = statements?;
        self.splicing.pop();
        // A top-level `return` ends the FILE it stands in, and reading
        // resumes in the requiring one -- so the file's statements get the
        // two ends the jump needs. Only a file that writes one carries
        // them; see `HirNode::FileEnd`.
        if statements.iter().any(|&s| ends_the_file(hir, s)) {
            statements.insert(0, hir.push(HirNode::FileEnd(crate::hir::FileEdge::Open)));
            statements.push(hir.push(HirNode::FileEnd(crate::hir::FileEdge::Close)));
        }
        // CRuby records a feature BEFORE it evaluates the file (which is what
        // makes a circular require answer `false` rather than recurse), so
        // the marker leads the spliced statements.
        statements.insert(
            0,
            hir.push(HirNode::FeatureLoaded {
                entry: spelled.display().to_string(),
                feature: gate,
            }),
        );
        Ok(statements)
    }
}

/// The constants a unit's body just added, both as full paths and as bare
/// LEAVES -- what [`LoaderState::unrun_unit_consts`] records.
///
/// Both spellings on purpose. The set is consulted by `defined?` and by the
/// constant fold to decide whether to ASK the run time, and those two ask
/// under the spelling their own site wrote -- sometimes `M::X`, sometimes a
/// bare `X` resolved through a cref they do not carry here. Matching one name
/// too many costs a fold, never an answer; missing one answers `nil` for a
/// constant the program does have.
fn fresh_unit_consts(hir: &Hir, before: &std::collections::BTreeSet<String>) -> Vec<String> {
    hir.const_write_names()
        .filter(|k| !before.contains(*k))
        .flat_map(|k| match k.rsplit_once("::") {
            Some((_, leaf)) => vec![k.clone(), leaf.to_string()],
            None => vec![k.clone()],
        })
        .collect()
}

/// Whether `node` can hand control back to the requiring file: a `return`
/// reachable from a spliced file's own top level, through the control-flow
/// forms alone. A `def`, a `class` body, a lambda and a block each open a
/// scope of their own, and a `return` written in one belongs to that scope.
fn ends_the_file(hir: &Hir, node: NodeId) -> bool {
    if matches!(hir[node], HirNode::Return(_)) {
        return true;
    }
    if hir[node].scope_kind() != crate::hir::ScopeKind::None {
        return false;
    }
    let mut found = false;
    hir[node].for_each_child(&mut |child| found |= ends_the_file(hir, child));
    found
}
