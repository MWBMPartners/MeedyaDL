# MeedyaDL: media preservation integration requirements

Status: proposed development/discovery requirements, 2026-10-11. No implemented support is claimed and existing milestones remain unchanged.

Use the [common media preservation and presentation contract](https://github.com/MeedyaSuite/MeedyaSuite-specs/blob/docs/cross-app-media-contract/standards/CROSS-APP-MEDIA-CONTRACT.md) alongside the [Converter research notes](https://github.com/MWBMPartners/MeedyaConverter/blob/docs/mp4-remux-preservation/docs/MP4-Remux-Preservation-Plan.md). These links reference draft working branches. Adopt a reviewed, commit-pinned contract before implementation/conformance claims; app-specific deviations need an explicit decision and capability report.

## Acquisition and post-processing requirements

Preserve every selected acquired representation through download/remux/enrichment, including native CEA-608 and CEA-708, HDR/Dolby Vision/HDR10+, stereo/multiview, audio configuration, offsets/priming, languages/roles, resources and relationships. An engine's default stream selection or subtitle-exclusion setting must not silently drop native captions. Caption exclusion requires an explicit service/track/standard decision.

Keep downloaded original metadata and Kodi XML/NFO/companions alongside normalized tags, source/provider provenance and checksums. Preserve unknown fields where safe. Lyrics conversion and subtitle generation are separate transformations; native captions must not automatically pass through a TTML/SRT/ASS/mov_text conversion pipeline.

Treat engine/backend/version capabilities as evidence, not guarantees from a file extension. Show preservation previews and unsupported selected features before remux/enrichment. A successful acquisition exit is not completion until required post-processing and verification finish. Retain sources on malformed trailer/configuration, cancellation or full disk.

Keep intentional codec companion tiers/compatibility alternatives even if their programme content matches. Configurable deduplication is disabled/recommend-only/opt-in proven consolidation, with separate quality policy and protected options; similarity/fingerprints alone cannot discard companions or caption services. No acquisition policy should implicitly authorize conversion losses.

### Configurable content-aware duplicate policies

If MeedyaDL ever removes or merges duplicates, the policy must be configurable (off, recommend only, or act only on proven duplicates), must look at content and not only names, and must keep intentional companions (other codecs or compatibility copies) and every caption service. Today MeedyaDL only skips same-quality duplicates when queueing, and never deletes a file on its own. This is a requirement note, not a claim of support.

### Measured capability evidence

What a tool or engine can do is decided by measuring the installed version, not by a file extension, a codec label or a version number. When a feature depends on a tool's ability, record what was measured (tool, version, what was tried) so a later change can be compared with it. This is a requirement note; no such report exists yet.

### Picture shape and speaker layout (#1550, #1554)

MeedyaDL copies and converts nothing about picture shape (aspect ratio, active format description) or speaker layout today. GAMDL and the other engines package the files; MeedyaDL only probes them. So there is no work now. Reopen both issues if a feature that converts or re-packages audio or video is ever planned. The shared place for this is MeedyaSuite-core: issue #137 (a reader for picture shape and active format description) and issue #138 (a table of what each encoder can do).

## Discovery and acceptance

Exercise caption-bearing acquisitions through all post-processing stages, deliberately malformed codec configuration, missing services, metadata-only enrichment, cancellation during companions, fallback/codec tiers and multiple editions. Verify full native preservation independently of progress signals and sample-only scans. Record exact engine versions/effective commands without cookies or credentials.

## Planning integration

Carry these cases into future implementation issues and regression fixtures. Inventory/preview, safe edits and evidence contracts come first; edition-aware synchronization and incremental edits are bounded investigations. Do not infer support from a successful mux, codec label, progress message or an archived tag. Structural/sample checks, exhaustive preservation and target playback are different verification levels.

## Caption naming, authoring and subtitle appearance follow-up

Follow the shared contract's [caption labels and explicit native authoring](https://github.com/MeedyaSuite/MeedyaSuite-specs/blob/docs/cross-app-media-contract/standards/CROSS-APP-MEDIA-CONTRACT.md#caption-labels-and-explicit-native-authoring) and [subtitle appearance/bitmap exploration](https://github.com/MeedyaSuite/MeedyaSuite-specs/blob/docs/cross-app-media-contract/standards/CROSS-APP-MEDIA-CONTRACT.md#subtitle-appearance-track-wide-placement-and-animated-bitmap-conversion). Proposed requirements include native 608/708 track/service naming, explicit subtitle-to-native-caption creation, whole-track PGS/DVB-Sub positioning and animated bitmap reconstruction. They do not claim implemented support or a delivery milestone.

Retain bold/italic/underline, colour/alpha, positioning, regions, fonts, outline/shadow, layering and dynamic styling whenever representable. Preserve exact originals and report source/target profile limits before conversion. Bitmap appearance is not semantic styling: OCR/style/animation recovery needs confidence and correction. Do not silently flatten animated captions or infer forced/SDH semantics from a display title.

Carry the practical native-caption investigation into fixtures: video-carried discovery beyond stream lists; both 608 fields and all 708 services; field-2-only samples; explicit inert packaging padding when required; evidenced source-to-presentation offsets; video association and caption ordering separate from defaults; independent payload/event readback. A backend's copy option is not proof of preservation. Full native 708 writing and Apple playback remain unverified.

The metadata-only naming trial verified a c608 handler label and existing object-name field while preserving media bytes, other tracks and caption sample tables. It did not validate universal title precedence or 708/player display. Prefer proven native naming for the chosen MP4/MOV profile; resolve localized tnam, object names and handler labels separately. Embedded services without a portable native label require a disclosed application/custom override, not silent stream splitting. Stable IDs, language, role, standard and service numbers survive renames.

Expose opt-in generation/embedding of CEA-608/708 from acquired SRT/SubRip, SSA/ASS or TTML/IMSC, with requested service/language/mode, label and target profile. Delegate to Converter and Subtitler's capable authoring/correction path; download success cannot mask failed post-processing. Preserve acquired rich sources, native captions and bitmap animation. Apply PGS/DVB positioning or conversion only under a selected policy, with per-feature losses and source provenance. Do not silently create 608 compatibility data, duplicate services or replace native captions. Encoder documentation demonstrates feasibility, not an installed/capable backend.

Acceptance backlog: Unicode/localized/empty caption labels, multiple services, naming precedence and all supported layouts; no-op/idempotence and failed-write rollback; source-style/profile mismatches; generated native captions with bandwidth/character/overlap limits; both fields/services and independent seek/render checks; whole-track PGS/DVB offsets including clipping/shared resources; palette-only animation, karaoke sweeps and manual correction. Use synthetic/licensed fixtures; supplied animation examples and output-player tests remain future work.

### Service inventory and display-mode UX

One c608 container track can expose CC1/CC2 in field 1 and CC3/CC4 in field 2; MediaInfo service entries are not necessarily extra physical tracks. A generic trial exposed two different languages under one track-level English label. Keep service-level language/name evidence separate from inherited track tags, never infer language or duplicates from channel number, and preserve both. Explain pop-on (prepare off-screen then reveal a block), paint-on (write into displayed text) and roll-up (append/scroll lines). “Type of the first event” describes only that observation; modes can change and startup punctuation need not represent later dialogue. Preserve state, preloading, clear/display timing, styles and seek restoration. 708 services/windows and carried 608 compatibility data are separate identities; native 608 inside digital carriage is not automatically native 708. Follow the [shared service/display-mode requirements](https://github.com/MeedyaSuite/MeedyaSuite-specs/blob/docs/cross-app-media-contract/standards/CROSS-APP-MEDIA-CONTRACT.md#caption-tracks-services-and-display-modes), including explanatory UI and mode-switch/multilingual fixtures.

### Multilingual caption selection

Track titles must summarize all evidenced languages; keep track labels and per-service language/role evidence separate. A multilingual native language value (where supported) does not select a service. Player chooses a physical track then a 608 channel or 708 service using manual choice or validated language/role mapping, with explicit unknown/default fallback. CC1/CC2 share field 1; CC3/CC4 share field 2, and none prescribes a language. 708 service numbers 1–63 are separate identifiers. Text services/XDS are not ordinary dialogue. Respect descriptor-specific meaning: ATSC A/65:2013 does not give its language field meaning for 608 digital_cc=0. Keep inspected/user-labelled language evidence and unknown/conflicting values; do not silently infer or invent a portable map. See [shared language-selection requirements](https://github.com/MeedyaSuite/MeedyaSuite-specs/blob/docs/cross-app-media-contract/standards/CROSS-APP-MEDIA-CONTRACT.md#language-selection-and-multilingual-track-naming). Include bilingual, descriptor-conflict, empty-service and unsupported-engine fixtures.

### Default native-language caption titles

Use `<Native language name 1> / <Native language name 2> / … [CC]` for new caption authoring or explicit rename/normalization, for example `English / Español [CC]`. Use accurate Unicode autonyms, not anglicized names/transliteration. List evidenced languages once in stable service/source order; retain region/script distinctions, unknown/conflicting states, original titles and user overrides. Untouched remuxes preserve existing names. Keep BCP 47/native codes and service mappings separate from display labels. Test accents, RTL/mixed scripts, encoding/length limits, deterministic order and idempotence. Follow the [shared naming convention](https://github.com/MeedyaSuite/MeedyaSuite-specs/blob/docs/cross-app-media-contract/standards/CROSS-APP-MEDIA-CONTRACT.md#default-caption-title-convention); it is a Meedya UX policy, not an upstream naming mandate.

### Tracked feature/discovery backlog

- [Opt-in subtitle-to-CEA-608/708 generation and service-aware post-processing](https://github.com/MWBMPartners/MeedyaDL/issues/1323)

## Ancillary data preservation and discovery roadmap (2026-10-11)

Preserve source data by default, subject to explicit user selection and verified target carriage. This includes both CEA-608 fields, CC1–CC4, text services T1–T4, XDS, CEA-708 services, Teletext (subtitle and general pages), and embedded programme/service/guide information from DVB and ATSC. Treat other or future formats as typed extensible records; do not assume an unidentified “DVG” label identifies a specific standard.

Field 2 is a transport distinction, not a subtitle language: retain its caption/text data and XDS without filtering it merely because Field 1 supplies the selected dialogue service. T1–T4 are text-mode services, distinct from CC1–CC4 caption services. XDS is ancillary data rather than a dialogue subtitle. Preserve native commands, payloads, field/channel/service IDs, sequence, timing, parity where applicable, associations and descriptors. Selecting no conventional subtitle tracks must not silently discard embedded ancillary data. A video transcode requires explicit extraction/reinsertion verification; stream copying alone is not evidence of complete retention.

Teletext preservation includes page/subpage identities, magazine, character sets, national options, control codes, colour/style/layout, updates, language evidence and relevant signalling. Distinguish subtitle pages from general information pages. DVB-SI and ATSC PSIP guide/service records require identity, table/version context, event timing and time references, original descriptors and provenance; record-derived metadata must not overwrite user or catalogue metadata silently.

Expose per-class and per-service opt-in/opt-out controls, with preservation enabled by default where supported, and explicit export/sidecar or alternate-container choices where necessary. MP4/MOV is not presumed to have a portable native mapping for every broadcast table or service. A sidecar/custom archival payload must be labelled as such; it does not constitute interoperable native playback. Never report full preservation when unsupported data was dropped. Keep an original/raw representation alongside any derived interpretation when feasible. Unknown data may only be copied with its necessary context; refuse unsafe relocation rather than invent semantics.

Every app must separately report identify, read/inspect, preserve, author/create, render/display and use capabilities by format/version/backend/platform. Add safe extension points for future types; unknown semantics are neither executable nor automatically authorable. Creation is an explicit action using a verified standards/profile-aware writer, with loss preview and validation. Parse source text and metadata as untrusted data, without executing links or actions.

MeedyaPlayer should offer readable language/service/page choices and optional text/guide views while retaining advanced inspection. MeedyaLibrary and MeedyaManager should index available services, raw versus interpreted guide metadata, provenance and capability limits, without hiding preserved data from inventory or treating broadcast claims as verified catalogue identity. Converter/Subtitler own explicit transformation/authoring controls; DL delegates appropriately; core supplies extensible models and policy; DB persists identities and evidence. These requirements apply suite-wide even if a backend cannot yet render or author a given type.

Acceptance fixtures: Field-2-only captions; mixed captions/text/XDS; multiple Teletext pages/subpages and character sets; DVB EIT/SDT/time and ATSC PSIP guide records; unknown descriptors; transcode versus remux; selective exclusion; unsupported MP4 carriage; raw round-trip verification, timing/service identity checks and readable nontechnical UI. Include malformed-input limits and clear partial-preservation reports.

Research references (not implementation or certification claims): [Goldman/TANDBERG 2008, sections 4.1–4.3](https://www.nab.org/documents/resources/paperGoldman.pdf), an engineering white paper; [ETSI EN 300 468 V1.18.1 (2023-12)](https://www.etsi.org/deliver/etsi_en/300400_300499/300468/01.18.01_60/en_300468v011801p.pdf), published DVB-SI reference including EIT and Teletext signalling. This bounded reference does not assert it is the latest edition. Implementation must pin the actual applicable Teletext, XDS, PSIP and carriage specifications and verify their profiles before claiming support.

### Ratings and content advisories

Preserve and explicitly author ratings with their scheme, region/jurisdiction, rating value, content dimensions/descriptors, event/programme scope, timing, original raw representation, authority/provenance and user-edit history. TV-MA is not a universal numeric age, and audience-measurement ratings are a different concept. Do not silently translate rating schemes or make unverified source labels authoritative. Keep conflicting XDS, broadcast guide, file-tag and catalogue values distinguishable; selecting a parental-control policy is separate from preserving metadata.

For ATSC 1.0, PSIP event Content Advisory Descriptors reference rating dimensions defined by Rating Region Tables: see [A/65:2013, sections 6.4 and 6.9.3](https://www.atsc.org/wp-content/uploads/2021/04/A65_2013.pdf). XDS is another carriage for content advisories, not an interchangeable authority for all digital receiver decisions. DVB parental-rating descriptors have their own country-specific semantics under EN 300 468. File-level rating tags/custom metadata can retain a declared rating but do not automatically retain native broadcast signalling or activate a player's parental controls. ATSC 3.0 and other systems require separate profile research.

ELI5: preserve the programme's information card as well as its picture and sound. A television can read the card to show a guide or a rating; a muxer can lose the card even when the movie looks unchanged. A label painted into the picture is separate from machine-readable rating data.

Illustrative uses: CC2/CC4 can carry additional or alternative caption services; their IDs do not mandate a language or special purpose. T1–T4 can provide general text information pages. XDS has practical uses for programme information and V-chip content advisories. These are format/use categories, not claims that any named broadcaster routinely populated every slot. Add verified real-world fixtures before claiming individual channel prevalence.

### Dynamic aspect ratio and active-picture preservation

Retain timed AFD (Active Format Description), bar data and applicable aspect/display signalling, including changes within a video stream. AFD is not a universal “IMAX switching” flag: it describes active-picture/display treatment; changing encoded geometry or sample/display aspect signalling, timed crop information and changing baked-in letterbox/pillarbox pixels are distinct mechanisms. Do not collapse a timeline into a single container-level aspect ratio or infer authorial intent from detected black bars.

Remuxing must verify applicable native signalling survives; transcoding must inspect, carry or explicitly transform per-frame/per-sequence metadata with correct timing and geometry. Resize/crop operations may invalidate source AFD/bar coordinates: recompute under an explicit validated policy or disclose loss, never blindly copy stale values. Preserve actual picture pixels by default; automatic crop/zoom is opt-in. Verify transitions with representative frames and metadata before/at/after boundaries, including subtitle placement and stereoscopic geometry.

Player should respect applicable signalling under a user-selectable fit/crop policy and avoid unwanted zoom; Library/Manager should inventory dynamic ranges/events rather than report one misleading value. Core/DB must store temporal geometry and provenance; Converter/Subtitler/DL must coordinate transformations. Backend/container support and authoring are individually verified, not implied by static metadata tags.

Primary research: [ATSC A/53 Part 4:2009, video user-data AFD and bar-data syntax/semantics](https://www.atsc.org/wp-content/uploads/2021/04/A_53-Part-4-2009.pdf). This is a bounded reference, not a latest-edition or cross-codec support claim.

### Supporting sources and examples

- [Apple QuickTime closed-caption media](https://developer.apple.com/documentation/quicktime-file-format/closed_captioning_media), [track names](https://developer.apple.com/documentation/quicktime-file-format/track_name_atom), and [user-data atoms](https://developer.apple.com/documentation/quicktime-file-format/user_data_atoms): caption carriage, relationships and naming research; distinguish QuickTime from ISO BMFF conventions.
- [ATSC A/65:2013](https://www.atsc.org/wp-content/uploads/2021/04/A65_2013.pdf), sections 6.9.2 and 6.9.3: service descriptors and content advisories; 608 language interpretation limitations remain important.
- [Sony XDS/text troubleshooting](https://www.sony.com/electronics/support/televisions-projectors/kd-36xs955/articles/00025071): manufacturer example of programme/station information, clock settings and V-chip ratings; explains the unexpected black text box.
- [Sony caption-service selector](https://helpguide.sony.net/vpl/phz51/v1/en/contents/TP1000768662.html): real product support for CC1–CC4 and Text1–Text4; evidence of receiver options, not proof that every service is broadcast.
- [Cablecast 608 versus 708](https://support.cablecast.tv/s/articles/captions-608-vs-708-caption-encodes-with-cablecast): vendor explanation of shared field bandwidth and common CC1/CC3 primary/secondary use; not a mandated language assignment.
- [GStreamer timed text to 608](https://gstreamer.freedesktop.org/documentation/rsclosedcaption/tttocea608.html) and [708](https://gstreamer.freedesktop.org/documentation/rsclosedcaption/tttocea708.html): concrete authoring feasibility examples; plugin limitations do not define format limits or select a project dependency.
- [Aegisub ASS tags](https://aegisub.org/docs/latest/ass_tags/), [TTML2 animation](https://www.w3.org/TR/ttml2/#animation-vocabulary), [IMSC 1.2 supported features](https://www.w3.org/TR/ttml-imsc1.2/#supported-features-and-extensions), and [ETSI EN 300 743 V1.6.1 (2018-10)](https://www.etsi.org/deliver/etsi_EN/300700_300799/300743/01.06.01_60/en_300743v010601p.pdf): style/animation and DVB subtitle conversion research; target profile and renderer limits must be tested.

Living web documentation is research observed on 2026-10-11, not a pinned implementation baseline. Exact source/version/status and conformance fixtures must be recorded when adopting a writer or parser. These links supplement the existing contract references and do not imply all features are implemented.

### Source-derived caption display modes

Prefer preservation of the source's native caption display commands and their timeline, including Pop-on, Paint-on, Roll-up, clears, memory swaps, positioning and mode changes. Never assign a whole-track mode from a probe's “first event” label. Native remuxing preserves command semantics; conversion preserves them where a faithful target representation exists and reports any approximation. Text sources without equivalent commands require an explicit configurable authoring policy; do not claim a generated mode was retained from the source.

### User caption presentation preferences

MeedyaPlayer and other rendering applications should offer source presentation by default, plus persistent user appearance preferences (font/size, colours, opacity/background, edge treatment and placement) where format/backend capabilities allow. Provide a clear source/default reset, per-profile settings, readable previews, and disclosure of unsupported overrides. Keep native service selection/language separate from presentation preferences. Playback overrides do not rewrite stored caption commands or mux metadata.

Preserve caption timing, mode changes and semantic layout when applying appearance preferences where possible. Forcing Pop-on/Paint-on/Roll-up or other temporal behaviour is a separate opt-in advanced transformation, with capability limits and warnings about altered presentation; it cannot be promised by every backend. Avoid obscuring important picture content or losing speaker/position distinctions without user awareness. Authoring/export edits in Converter/Subtitler remain explicit and show what is changed.

## Multi-region classification records and source precedence (2026-10-11)

Suite-wide default: return and preserve ALL rating/classification records found in the source, including multiple countries, schemes, regions, dimensions and time/programme scopes. Do not choose one locale and discard the rest, replace source values through automatic lookup, or silently collapse conflicts. Source precedence is an information-preservation rule, not proof the embedded claim is correct or the applicable parental-control authority. A user may explicitly select/override a displayed or exported value; retain the originals and edit provenance.

Model ratings as a collection, not a scalar: scheme/authority ID and version, country/region/subregion, raw code/label and language, content advisories/dimensions, work/edition/cut/episode and distribution-medium scope, applicable event/time range, original carrier/location/raw bytes, source-versus-manual-versus-provider origin, evidence URL/provider decision ID/date and retrieval date, match confidence and user overrides. Distinguish missing, unknown, unrated, exempt and conflicting records. Never equate TV-MA with an arbitrary numeric age or automatically translate one jurisdiction's decision into another.

Container-specific mappings require verification. Matroska assigned tags support COUNTRY nesting with LAW_RATING; RATING is a personal preference score and must not be confused with classification. Multiple country records can therefore be represented as tags, with scope/extra provenance mapped carefully. MP4/MOV can store multiple metadata records/custom representations, but no universal multi-jurisdiction ratings convention or ubiquitous player support is assumed. Preserve native XDS/PSIP/DVB information where applicable carriage is supported, plus separately labelled derived file metadata. Unsupported native carriage requires an explicit alternate-container/sidecar/archive option and a loss report; custom storage is not native broadcast interoperability. Apply the same capability-discovery approach to other containers.

Converter/Manager/Subtitler metadata tools should permit manual additions and explicit provider-assisted enrichment. Provider adapters should prefer documented official APIs or authorised data feeds; public search pages do not establish a public API or reuse licence. Candidate authorities include BBFC (UK), FPB (South Africa), Australian Classification, and relevant national European authorities. Do not invent a single EU film-rating authority or treat game ratings as film classifications. Discover endpoint availability, credentials, terms, attribution, caching, logos and rate limits individually; where no usable API exists, offer evidence-linked manual entry or an authorised import.

Match the exact release/cut/medium and episode, not title alone. Preview matches and proposed additions; ambiguous matches require user selection. Retrieved values append by default and never overwrite source records automatically. User-assigned ratings remain labelled user-assigned, not official certification. Preserve a full collection even when a target tag/player exposes one selected rating; show which representation retains the remainder.

Player/Library/Manager should show source ratings by default, allow regional filtering without destroying other records, disclose origin/conflicts and separately configure parental-control policy. Core/DB provide reusable models and provenance; DL may enrich through explicit opt-in; Converter exports per-container verified mappings. Requirements apply across all Meedya applications. Library-specific repository handoff remains pending repository discovery.

Acceptance: multiple regions and schemes; repeated/conflicting ratings; mixed XDS/PSIP/DVB/file tags; unknown codes; provider outages; ambiguous editions; user-added versus official decisions; source-default display and no automatic overwrite; complete remux/readback and explicit export limitations.

Sources: [Matroska assigned tags: COUNTRY and LAW_RATING](https://www.matroska.org/technical/tagging.html); [ATSC A/65:2013 §6.9.3](https://www.atsc.org/wp-content/uploads/2021/04/A65_2013.pdf), multiple rating-region entries; [ETSI EN 300 468 V1.18.1 (2023-12)](https://www.etsi.org/deliver/etsi_en/300400_300499/300468/01.18.01_60/en_300468v011801p.pdf), parental-rating descriptor; [BBFC](https://www.bbfc.co.uk/) and [terms](https://www.bbfc.co.uk/terms-and-conditions); [FPB classification decisions](https://fpb.org.za/classification-decisions/); [Australian Classification database](https://www.classification.gov.au/titles/database); [European Commission audiovisual protection framework](https://digital-strategy.ec.europa.eu/en/policies/avmsd-protection-minors). These official sources identify standards/providers, not confirmed public API availability. Web references observed 2026-10-11; implementation must pin actual standards/profile versions and provider contracts. Research/roadmap only, no implemented support claim.

### Catalogue and storefront rating providers

Include extensible opt-in provider adapters for Google Play/Google's applicable movie-TV catalogue, Apple TV/iTunes storefronts, IMDb, TheTVDB, TMDB and other providers. Storefront/app/game ratings and popularity/star scores are not interchangeable with movie/TV parental classifications. Verify the actual product, current access method, territory and rating fields rather than assume all named services expose an equivalent public API.

Keep provider source, storefront/country, original scheme/code, title/edition/medium match, provider IDs, timestamps, evidence and licensing/attribution alongside each fetched record. Distinguish a catalogue's report of an authority's decision from direct authority evidence, and community content advice from formal classifications. Opt-in enrichment appends by default; source data remains the default returned collection. An explicit user override may select a value without deleting originals. “Global ratings” denotes all applicable regional records, not a synthetic universal certification.

Document access/credentials, permitted caching/reuse, field coverage, rate limits and offline/failure behaviour per adapter. Do not use undocumented storefront scraping as an assumed integration. Verified research examples: [TMDB movie certifications/release dates](https://developer.themoviedb.org/reference/movie-release-dates), [TMDB television content ratings](https://developer.themoviedb.org/reference/tv-series-content-ratings), [TheTVDB API/data overview](https://www.thetvdb.com/about), [IMDb licensed Parents Guide dataset documentation](https://data.imdb.com/documentation/bulk-data-documentation/data-dictionary/parentsGuide), and [Apple archived iTunes Search API overview](https://developer.apple.com/library/archive/documentation/AudioVideo/Conceptual/iTuneSearchAPI/index.html). Archived Apple documentation is research only, not proof of current Apple TV coverage or endpoint availability. Google and all remaining integrations require individual feasibility/access verification before implementation.

### Standards plus MeedyaMeta preservation

Use applicable standard metadata/signalling mappings wherever possible AND embed a complete versioned MeedyaMeta custom representation of the classification collection, including standard-mapped records and information not expressible by those mappings. Extend this principle to other preservation metadata through explicitly defined typed schemas. MeedyaMeta supplements standards and must not masquerade as standard-native signalling.

Define the authoritative MeedyaMeta namespace, schema/version, typed record identities, encoding, size limits and container-specific carriage in the shared contract/core before implementation; do not invent an unregistered standard atom or override reserved fields. MP4/MOV custom metadata and Matroska custom tags require individually documented, tested mappings. Unsupported containers use a clearly associated sidecar/alternate output with explicit disclosure rather than silently omit the collection.

Include source/provider/user provenance, raw-versus-interpreted values, scope/timing, conflicts, unknown extension fields, standard-field mapping references and synchronization state. Standard and custom copies must not be displayed as duplicate ratings. Preserve both on disagreement and expose the discrepancy; never resolve it by erasing source values. Explicit edits update affected representations transactionally where supported and record lineage; exporting one selected standard rating must still retain the full collection in MeedyaMeta.

All Meedya applications should read/preserve known schemas and safely retain unknown versions/fields without pretending to interpret them. Validate parser resource limits and untrusted payloads. Test write/read/remux/round-trip survival, Unicode, multiple regions, unknown fields, partial mapping, source precedence and third-party tool loss of custom metadata. Third-party readers may ignore MeedyaMeta; it is an archival/inter-app representation, not a promise of external player support. Store data only where provider terms permit embedding; otherwise retain permitted identifiers/provenance and disclose excluded payloads.

### Central metadata ownership

Use the shared contract's [central metadata catalogue](https://github.com/MeedyaSuite/MeedyaSuite-specs/blob/docs/cross-app-media-contract/standards/CROSS-APP-MEDIA-CONTRACT.md#central-metadata-catalogue-and-meedyasuite-core-ownership) and the [core implementation roadmap](https://github.com/MWBMPartners/MeedyaSuite-core/issues/112). Specs owns the versioned field definitions and standards references; core owns shared typed models, validation, serialization/migrations, preservation/conflict policies and capability APIs. This app consumes those contracts rather than creating a divergent MeedyaMeta schema or claiming a planned field is supported. App UI, backend/container operations and provider integrations remain separately verified. Source records are returned/preserved by default, with standard mappings plus full permitted MeedyaMeta preservation and explicit overrides.

## Experimental carriage, caption authoring and suite roadmap (2026-10-16)

Research/design requirements only. No native DVB/Teletext MP4/MOV mux, private-carriage prototype, authored 708 output or target-player test was executed for this update.

### Research findings

Original DVB-Sub/Teletext bytes can be archived in a designed private extension. A usable timed subtitle track additionally needs sample framing, codec configuration, descriptors, timing/state reconstruction and a cooperating reader/decoder. This review has not established widely interoperable native DVB-Sub/Teletext subtitle carriage in MP4/MOV. An inspected registry's absence is not a proof of impossibility.

Correct earlier shorthand about TrueHD being simply outside MP4 standards: MP4RA registers mlpa (MLP audio), and FFmpeg implements a specific dmlp/TrueHD writer. Registration does not prove every file/brand/profile conformant; experimental muxer gates and player support are separate questions. DVB/Teletext cannot acquire equivalent support just by forcing a codec tag.

GPAC has a generic sample-description path, including GMCW/GMCC wrapping for certain otherwise unmapped codecs. This is a credible investigation lead, NOT a tested DVB/Teletext mux command or a standard mapping. Internal dvbs/dvbt identifiers are not proof of ISO sample-entry registration. Do not relabel native data as c608/c708, DVD/VobSub, tx3g or stpp. MOV, generic ISO BMFF/MP4, CMAF and device/DASH profiles must be assessed separately.

Some readers skip unknown tracks; others reject the file, mis-select defaults or discard custom data during remux. Fallback tracks do not guarantee whole-file compatibility. Test open, seek, track/service selection, captions and third-party remux survival on each claimed platform/backend.

### Explicit opt-in for experimental export

Source preservation remains the default policy. Creating private MP4/MOV carriage requires a separate explicit opt-in: **Preserve DVB/Teletext originals in experimental/private MP4/MOV carriage**. Expose it only after the chosen implementation passes verification, with clear states: experimental playable timed track, extractable archive, or unsupported.

Offer independent options for verified native carriage, private timed carriage, embedded archive, original-capable container/sidecar package, and compatible derived subtitle rendition. Show retained/converted/archived/dropped content, known target support and exact losses before execution. No silent OCR, burn-in, stripping or codec mislabelling.

MeedyaMeta should use a versioned manifest plus bounded binary storage/references, not huge inline text tags by default. Preserve source payloads, codec private/configuration, page/service/PMT descriptors where available, timing transforms, discontinuities and state required for recovery. Record source/native/derived IDs, hashes, language/role evidence, mapping version and reconstruction dependencies. Distinguish elementary-payload retention from full TS packet/PCR/M2TS arrival-timestamp retention. An MKV may lack original transport context: disclose missing data, never invent it. This roadmap assigns no final private FourCC/UUID/brand.

DVB-Sub preservation covers composition/ancillary page IDs, segments/order, display/page/region/object/CLUT state, shared resources, acquisition changes, clears and animation. Teletext preservation covers selected subtitle AND general pages/subpages, magazines, national character options, controls/mosaics and timed updates. CEA fields/services/T1–T4/XDS remain independent.

Compatible alternatives:
- Teletext decoding to timed text, retaining representable text/style/position/language with explicit losses.
- DVB bitmap rendering into a researched IMSC Image Profile rendition. This can avoid OCR for visual reproduction, but is converted presentation, not original DVB commands. Exact ISO BMFF sample/resource packaging and target support require verification; generic stpp support does not guarantee Image Profile rendering.
- Optional OCR-derived text with confidence/correction and retained original. Preserve original plus converted rendition and lineage; subtitle fallback may need Meedya-specific selection logic rather than a universal native relationship.
- Safe alternate-container/sidecar export where embedded preservation is unverified. Clearly distinguish data outside the MP4 from embedded data.

### Text-to-608/708 authoring

Converter #548, Subtitler #20 and DL #1323 already track this goal; extend them rather than duplicate it. Explicitly author 608, native 708, or native 708 plus 608 compatibility from validated SRT/SubRip, SSA/ASS, TTML/IMSC and other text inputs. Preserve source text/resources; generated captions are derived content, not recovered original CC or lossless conversion.

GStreamer's 608 encoder source and 708 encoder documentation demonstrate feasibility. The inspected 708 plugin accepts UTF-8 and emits cc_data; it has service/mode controls and optional 608 compatibility currently limited by that implementation to channels 1/3. Plugin restrictions are not format restrictions. ccconverter repackages caption data; carried 608 compatibility is not itself native 708 semantic services.

Choose channel/service, language evidence, mode, frame rate, line/column limits, style mapping and scheduling explicitly. Preserve source semantics where possible; plain text has no original CC mode. Validate unsupported characters/scripts, bidi, accents, overlaps, simultaneous speakers, bandwidth/preloading, clears and reading speed. Never silently truncate/substitute or infer forced/SDH from generation. Rich ASS/TTML layout and animation may need approximation or rejection.

Packaging is a separate gate: valid native c608/c708 sample structures/video associations, or a verified codec user-data/SEI path. GStreamer documents H.264 caption SEI insertion into already encoded video: pixel re-encoding need not always be required, but encoded bytes change. Verify frame display/decode ordering, timing, existing caption merge policy and preservation of unrelated SEI/HDR/Dolby Vision data. Other codecs/platforms need their own tested path. Encoder output is not automatically an MP4 track.

Acceptance: independent decode/render/readback, full cue/character checks, service/mode/clear/seek state, existing captions, exact unchanged source tracks, allowlisted bitstream changes and target-player results. Source default/override policies and standard-plus-MeedyaMeta metadata remain applicable. Preserve app licensing/engine boundaries; no new dependency is selected here.

### Suite features to round out the workflow

These are proposed design priorities, not claims of novelty or implemented capability:
1. Preservation preflight and before/after inspector: stream/service/relationship/dynamic-data inventory and retain/transform/archive/drop evidence.
2. Reversible originals plus accessible/searchable renditions: related native/derived tracks, extraction/recovery and a readable provenance graph.
3. Versioned per-device compatibility lab: measured open/seek/HDR/stereo/caption/default/fallback/remux results, producing evidence-based export profiles.
4. Subtitle/caption semantic and rendered QC: missing cues/characters, drift/overlaps/reading speed, style/position comparisons, screen-safe areas and correction workflow.
5. Edition-aware alignment: fingerprint-assisted piecewise rational timing proposals for differing cuts/intros/frame rates, previewed and explicitly accepted.
6. Relationship editor and playback-policy simulator: supported audio fallbacks, forced/full/following subtitles, language/service choice and preferences, with native/custom distinctions.
7. Reproducible transactional jobs: saved mappings/policies, backend versions, hashes, resume/rollback and portable verification receipts; omit private paths by default.
8. Accessible CC/Teletext/guide browser: simple service/page/language choices, general information pages, ratings and advanced optional inspection.

Specs/core own common manifests, capability/evidence and identity/timing/relationship contracts; Converter implements mux/export/extract/verify; Subtitler owns authoring/QC/preview/correction; Player implements verified native/custom decoding and selection; Manager/Library inspect and organise; DL delegates explicit post-processing; DB persists models/evidence. Apple/system-player support is not implied by Meedya support. Library's direct repository remains undiscovered. Stage models/fixtures first, then standard adapters/authoring; private carriage stays experimental until recovery and target tests pass.

### Primary sources and bounded observation locks

Observed 2026-10-16. Implementation snapshot refs below were checked against the stated file blob IDs. These are research observations, not changes to the normative Matroska source lock or complete standards/conformance audits.

| Source | Evidence and boundary |
| --- | --- |
| [MP4RA registry](https://mp4ra.org/registered-types/codecs) | mlpa, c608/c708, tx3g/stpp registrations; dedicated native DVB/Teletext mapping not established by inspected list |
| [FFmpeg MOV writer](https://github.com/FFmpeg/FFmpeg/blob/5cb9fcd21167cf2f5a2852ea582997bbd0055521/libavformat/movenc.c) | mov_write_dmlp_tag and codec handling; Git blob SHA-1 2c349ef663be7d172cfddc55eb08fb3a3ad9c6c6 |
| [GPAC ISO muxer](https://github.com/gpac/gpac/blob/39c23ed6f027741c154cd1fe4adbc087a503cc4b/src/filters/mux_isom.c) | generic description/GMCW/GMCC branch; Git blob SHA-1 25033a2e8283dcca686e44372de9f9c0f4c40cb4; not a DVB playback proof |
| [GStreamer 608 writer](https://github.com/GStreamer/gst-plugins-rs/blob/569290a2c3efb4f9e4ce8efa3eb49ed7a46f4bdf/video/closedcaption/src/tttocea608/imp.rs) | scheduling/bandwidth/command authoring; Git blob SHA-1 90751abbad84c65daa4331bf1ea5211e0d9efecb |
| [GStreamer 708 writer](https://gstreamer.freedesktop.org/documentation/rsclosedcaption/tttocea708.html) | timed UTF-8 to cc_data, mode/service/compatibility controls |
| [H.264 SEI insertion](https://gstreamer.freedesktop.org/documentation/closedcaption/h264seiinserter.html) | documented insertion into encoded H.264; version/platform availability must be checked |
| [Caption packaging converter](https://gstreamer.freedesktop.org/documentation/closedcaption/ccconverter.html) | raw/s334-1a/cc_data/CDP; do not infer arbitrary semantic upconversion |
| [Apple caption media](https://developer.apple.com/documentation/quicktime-file-format/closed_captioning_media) | QuickTime native caption carriage, not universal MP4 player support |
| [ETSI EN 300 472 V1.4.1](https://www.etsi.org/deliver/etsi_en/300400_300499/300472/01.04.01_60/en_300472v010401p.pdf) | Teletext DVB PES/data-unit carriage; no MP4 mapping inferred |
| [ETSI EN 300 743 V1.6.1 (2018-10), §§5–8](https://www.etsi.org/deliver/etsi_en/300700_300799/300743/01.06.01_60/en_300743v010601p.pdf) | DVB subtitle state/segments |
| [ETSI TS 103 285 V1.4.1 (2023-09), subtitle codecs table](https://www.etsi.org/deliver/etsi_ts/103200_103299/103285/01.04.01_60/ts_103285v010401p.pdf) | EBU-TT-D/stpp in this DVB-DASH profile, not native bitmap retention |
| [W3C IMSC 1.2, §§6.3/10 and Annex D](https://www.w3.org/TR/ttml-imsc1.2/) | image subtitles and text alternatives; conversion/packaging/rendering remain distinct |

Living documentation can exceed installed/released builds. Pin applicable specification edition/status/errata and implementation/build/licence before adopting a path. No claim these ETSI editions are the latest. Documentation validation does not demonstrate media preservation.
