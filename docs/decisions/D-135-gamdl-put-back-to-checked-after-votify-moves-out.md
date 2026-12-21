# D-135 — After votify moves out of the shared Python, GAMDL is put back to "checked" automatically

- **Date:** 2026-12-21
- **Question:** When an existing install is moved over and GAMDL's record is marked "not checked" (because the Spotify add-on once changed the shared Python), should MeedyaDL quietly reinstall that same GAMDL version from its checked list?
- **Answer:** Yes, automatically (D-103: no step asked of the person). Same version, from MeedyaDL's checked list only, about 17 MB, one activity-log line. If no checked list covers the installed version, nothing is done and the record honestly stays "not checked".
- **Rules out:** Asking the person first; leaving GAMDL "not checked" when a list could fix it; installing a different GAMDL version.
- **Implemented in:** `engine_env::migrate::one` (calls the existing `gamdl_install::install` with the reinstall route and no unchecked consent).
- **Issue:** #1584
- **Supersedes:** No decision record. Part of D-128.
