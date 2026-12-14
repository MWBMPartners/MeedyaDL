<!--
  MeedyaDL Help Documentation
  Copyright (c) 2024-2026 MeedyaSuite
  Licensed under the MIT License. See LICENSE file in the project root for details.
-->

# Troubleshooting

This page helps you fix common problems in MeedyaDL. Find your problem below and follow the steps. If nothing works, see [Reporting a Bug](#reporting-a-bug) at the end.

---

## Start Here

When something goes wrong, MeedyaDL shows a short message that says what happened and what to do next. The technical text behind the message is folded away under **Details**. On a failed download in the Queue or History, it sits under the short summary. Open **Details** when you report a problem, because that text helps us find the cause.

MeedyaDL sorts problems into a few groups: sign-in, connection, format, not found, too many requests, and helper tools. The sections below follow those groups.

Three quick checks fix many problems:

1. Check that you are online.
2. Re-import your cookies (see [Cookie Management](cookie-management.md)).
3. Look at the **Activity** page in the sidebar. It shows what MeedyaDL was doing when the problem happened.

---

## Common Errors and Solutions

### Sign-in and Cookie Errors

#### "Authentication failed"

Your Apple Music cookies have run out or are not valid. This is the most common error. It usually means your browser's Apple Music session ended after you last exported cookies.

- **Fix:** Sign in to Apple Music in your browser, export your cookies again, then import the new file in **Settings > Cookies**. See [Cookie Management](cookie-management.md) for step-by-step help.

#### "Cookie file not found"

MeedyaDL is set to use a cookie file that is no longer where it expects. It may have been moved or deleted.

- **Fix:** Import your cookie file again in **Settings > Cookies**. That saves the new location.

---

### When You Are Offline

MeedyaDL checks your internet connection before each download. If you are offline when you add a download, it is still added to the queue. It will not start until you are back online. A message says: **"Download queued — no internet right now. They will start automatically when the connection comes back."**

When you are back online, waiting downloads start by themselves. If you have turned off **Auto-Start Downloads**, press **Start** on the Queue page. Cookies are not checked while you are offline.

Downloads that fail only because of your connection do not create an error report.

---

### Connection Errors

These include timeouts, name-lookup failures, and problems on Apple's side. MeedyaDL tries again by itself up to 3 more times (4 tries in all) before it reports a failure. The tries come straight after each other, so if your connection is down, all of them fail. Wait until you are back online, then retry the item yourself.

#### Timeout or lookup failure

- **Cause:** Your internet is down or unstable.
- **Fix:** Check your connection. Try opening `https://music.apple.com` in your browser. If that works and the error stays, try again in a few minutes.

#### Server errors

- **Cause:** Apple Music is having problems or is being worked on.
- **Fix:** Wait a few minutes and try again. You can check [Apple's System Status page](https://www.apple.com/support/systemstatus/).

#### Behind a firewall, proxy or VPN

MeedyaDL follows your computer's proxy settings. On a work network, make sure Apple Music is allowed. If you use a VPN and downloads fail, try turning it off to see if it is the cause.

#### Downloads stuck at 0%

- Check your internet connection.
- Cancel the download and add it again.
- Open **Settings > Tools** and check that FFmpeg is installed.

---

### Format and Quality Errors

#### "Requested quality not available"

Not every track or video comes in every format.

- **Cause:** The format you chose is not offered for this item.
- **Fix:** Turn on **Enable Fallback Chain** in **Settings > Codec & Resolution**. MeedyaDL then tries the next format on your list. You can also pick a different format before you download. See [Fallback Quality](fallback-quality.md) and [Quality Settings](quality-settings.md).
- **Tip:** ALAC (lossless) is offered for the most tracks.
- **Video:** Video resolution never causes this error. It is a ceiling, so you always get the best the video has at or below your choice.

#### An extra format copy was not made

You turned on **Companion Downloads** but one extra copy is missing.

- **A file with the same name was already there.** Extra copies never replace a file. The Activity page says how many extra copies in that format were not made because a file with the same name was already there. Move or rename the old file, then download again.
- **The format is not offered for that song.** The Activity page says so, and the song is left out of that format.
- **Downloading an album again does not refresh extra copies** that are already in the folder.

See [Quality Settings](quality-settings.md#companion-downloads).

#### Some tracks skipped (partial album)

Only some tracks downloaded, and the Activity page says "Requested format is not available" for the rest.

- **Cause:** The special format you picked (such as Dolby Atmos) is not offered for every track on the album.
- **What MeedyaDL does:** It spots the gaps and downloads the missing tracks in a more common format, without touching files that already worked. The Activity page shows "Gap-fill complete" when this succeeds.
- **If that also fails:** Choose a common format such as **ALAC** or **AAC**. If your lossless downloads need the wrapper, check that it is on (see below).

#### Output file won't play

- **Cause:** Your player does not support the format. This is most common with lossless (ALAC) and high-resolution files.
- **Fix:** Try [VLC](https://www.videolan.org/vlc/), which plays almost everything. For files that work on the most devices, download in **AAC**.

---

### Not Found Errors

#### Content not found

- **Cause:** The item was removed from Apple Music, the link is wrong, or the item is not offered in your region.
- **Fix:** Open the link in your browser at `https://music.apple.com`. If it is gone there, it can't be downloaded.

#### Link from another country

If you paste a link from another country (for example a `/us/` link while your account is in `gb`) and the album is not available there, the download first fails with "Resource Not Found".

- **What MeedyaDL does:** It tries once more with your own region. The Activity page says so, for example: `Storefront 'us' returned no catalog entry — retrying with your account region 'gb'…`. If the album exists in your region, the download works with no more action from you.
- **If both fail:** The Activity page says `Album not available in 'us' or 'gb'`, and the item shows as failed. The album may be region-locked or removed.
- **To turn this off:** Untick **Settings > General > Auto-retry with your region when a URL's storefront fails**.

<details>
<summary>More detail: why the region retry happens only once</summary>

The retry is limited to one go so that two links whose albums are not available in each other's region cannot bounce back and forth forever. Pressing **Retry** on the item gives it a fresh try.

</details>

---

### Too Many Requests

Apple limits how many requests one account can make in a short time. You are most likely to hit it part-way through a big album, playlist or whole discography. The download starts well, and then every remaining track fails.

- **What MeedyaDL does:** It pauses the queue by itself so it does not make things worse. Files already downloaded are kept.
- **Fix:** Wait. The pause usually lasts **1 to 2 hours or more**, not minutes. Then click **Resume** on the Queue page. Only the missing tracks are fetched.
- **To avoid it:** Download in smaller batches, a few albums at a time instead of a whole discography.

---

### Playlist File Problems

If you turn on the option that saves a playlist file (`.m3u8`), the **first** track of a playlist can fail while the rest download fine. This is a known problem in a tool MeedyaDL uses, and the fix has to come from its makers.

- **Fix:** Retry the failed first track on its own, or download the album it belongs to. Turning the playlist-file option off also avoids the problem.

---

### When MeedyaDL Could Not Save Changes to a File

After a download, MeedyaDL adds details to your files (track information, lyrics, loudness values and so on). Each change is made on a copy of the file, which takes the file's place only once it has been checked. If a change cannot be saved, the download finishes **with warnings**, and the queue item says why. The **Activity** page lists each file. Apart from the "stopped part-way" case below, the file is left exactly as it was.

| Message | What to do |
|---|---|
| "Not enough free disk space to save …" | Free up space. Each change needs room for a full copy of the file. MeedyaDL tries again by itself when it next starts, or the next time it saves that file. |
| "… other names (hard links) MeedyaDL could not find …" | The file also appears under other names in folders MeedyaDL does not search. Add those folders under **Settings > Advanced > Saving Changes to Files**. When you save that setting, MeedyaDL goes back and saves the file by itself. |
| "… an earlier save is unfinished …" | Restart MeedyaDL, or the other MeedyaSuite app that began that save, so it can finish it. |
| "… stopped part-way …" | Every name of the file still opens a whole file. MeedyaDL finishes the change when it next starts. |
| "… busy or the drive did not answer …" | Close programs that may be using the file and check the drive is connected. MeedyaDL tries again by itself when it next starts, or the next time it saves that file. |
| "… only in the cloud …" | MeedyaDL does not open a file that is only stored online. Download it to this computer first (for example with your cloud drive's "keep on this device" choice). |
| "… could not be saved …" | The activity log gives the reason, for example a file that is read-only or damaged. |

You may also see a note about the drive itself, for example that it cannot lock files. The change was saved; the note explains what the drive could not promise.

When a change cannot be saved for now (a full disk, a busy drive, or other names it could not find), MeedyaDL keeps the change and saves it by itself when it next starts, or just before it next saves that file. You do not need to download anything again. If the file has changed in the meantime, it is left as it is and the kept change is dropped; the **Activity** page says so. A kept change is also dropped after 90 days. How many times MeedyaDL keeps trying is set under **Settings > Advanced > Saving Changes to Files**.

A message called **Unfinished file changes** when MeedyaDL starts means a change from an earlier run needs your attention. The Activity page names the files.

**FLAC files with no spare room for tags** are left untouched. Adding details to such a file today would risk damaging the music.

<details>
<summary>More detail: temporary files beside your music</summary>

While saving, MeedyaDL may briefly create files beside your music whose names begin with `.meedya-save-`, `.meedya-link-` or `.meedya-kept-` and end in `.tmp`, with matching files ending in `.lock`. They are normally removed straight away. Ones left behind are cleared up after seven days, but only when nothing could be lost by removing them. A file kept because it may be the only good copy of something is reported to you and is not removed.

Never delete a `.lock` file that holds a save number unless you have checked every name of the file it belongs to: it is what tells MeedyaSuite apps that a save is unfinished.

</details>

---

### A Download Says a File Failed Its Check

After a download from Apple Music, MeedyaDL checks each new song and music video. If MeedyaDL closes, or you cancel, while it is still checking, it checks those files the next time it starts. If one fails, MeedyaDL repairs it by itself where it can: it downloads that one song or video again, checks the new copy, and puts the good copy in the damaged file's place. You do not need to do anything. This happens even when **Overwrite Existing Files** is off, because the damaged file is MeedyaDL's own unfinished download. The damaged file is not kept.

| Message | What it means |
|---|---|
| "… was damaged, so MeedyaDL downloaded it again and put the good copy in its place." | Repaired. Nothing is left to do. |
| "… is damaged. MeedyaDL will download it again and replace it by itself next time it starts." | A good copy could not be put in place yet, for example because you were offline or the drive was busy. MeedyaDL tries again by itself. |
| "… could not get a good copy after several tries." | The file was kept as it is. |
| "… could not confirm the file is unchanged, so it was left as it is." | MeedyaDL only replaces a file that is exactly as it saved it. |
| "… its drive cannot show whether it has changed …" | Some drives do not keep enough information about files, so MeedyaDL leaves the file alone. |
| "… cannot confirm its exact sound format …" (for a video, "video format") | MeedyaDL only replaces a file when it can be sure the new copy matches. It could not be sure, so the file was kept. |
| "… is too badly damaged for MeedyaDL to read its details …" | MeedyaDL cannot tell what the file should be, so it was kept. |
| "… cannot tell which song it is …" (or video) | The file does not say which Apple Music song or video it is, so it was kept. |
| "… cannot ask Apple Music for just this song …" (or video) | MeedyaDL could not request that one item on its own, so the file was kept. |
| "… could not replace it." | For example, the file or its folder cannot be written to. The file was kept as it is. |
| "… MeedyaDL cannot show it saved this file in this download …" | The file was there before, so it was left alone. |
| "… was changed after MeedyaDL saved it, so MeedyaDL did not check it." | Something else changed the file first, so MeedyaDL left it alone. |
| "… is no longer there, so it was not checked." | The file was moved or deleted before MeedyaDL could look at it. |
| "… could not be checked after several tries, so MeedyaDL stopped trying." | The file was kept as it is. Nothing is known to be wrong with it. |
| "Its damaged files were repaired when MeedyaDL next started." | A download that had been marked failed is now complete. |
| "… (automatic repair is off)." | Repair is switched off under **Settings > Advanced > Checking Downloaded Files**. The file was kept. |
| "MeedyaDL could not check … file(s) yet …" | Nothing is known to be wrong. MeedyaDL checks them again by itself, and installs FFmpeg if it is missing. |
| "All files failed their check: …" | No file passed, so the download is marked failed. What happens to each file is said after those words. |
| "Checking is set below the recommended level …" | A check is lowered or switched off under **Settings > Advanced > Checking Downloaded Files**. |
| "… could not list the files this download wrote …" | These files were not checked. They were kept. |
| "The check result … could not be saved …" | The warning is shown, but MeedyaDL will not remember it. |

<details><summary>More detail</summary>

A new copy replaces a damaged file only when it is the same song or video, the same Clean or Explicit version and the same format, and passes its own check.

There are several kinds of AAC, and a file does not say which kind it is. MeedyaDL therefore also compares the sound in the new copy with the sound in the damaged file. If they do not match, it tries the other likely kinds, using at most four downloads for one file. If none matches, or the sound cannot be compared (for example when the very start of the file is damaged, or the song is very short or mostly quiet), the damaged file is kept as it is.

</details>

Files that failed or could not be checked are listed in the album's `manifest.meedyadl` file, or in MeedyaDL's own settings folder when there is none. An entry is removed once the file passes or has been repaired.

---

### Helper Tool Errors

#### Missing tools

MeedyaDL needs helper programs, such as FFmpeg. If one is missing or damaged, you see a tool error.

- **Fix:** Open **Settings > Advanced > Setup** and press **Re-run Setup Wizard**. It installs what is missing and does not change your other settings. You can also press **Reinstall** next to a tool in **Settings > Tools**.
- **Tools you installed yourself:** If you installed a tool with a package manager (Homebrew, MacPorts, apt, dnf, pipx, Scoop or snap), MeedyaDL uses that copy and does not download another. The wizard marks it with a **Homebrew** or **System** badge. Updates stay with the package manager that installed it. If a tool you installed still shows as missing, check that it is a recent enough version, then reopen the wizard.

#### Python stopped working after a system update

If you told MeedyaDL to use a Python already on your computer, and you later upgrade or move that Python (for example with `brew upgrade python`), MeedyaDL's Python setup can break.

- **Fix:** Reopen the **Python** step of the setup wizard. MeedyaDL notices this and offers a **Rebuild** button. If the old Python is gone, pick another from the list, or let MeedyaDL download its own copy.

#### Downloads fail after trying GAMDL 4

GAMDL 4 has not been tested on real downloads yet, so problems are possible.

- **A message about lyrics:** **Synced Lyrics Only** (Settings > Lyrics) does not work with GAMDL 4. Turn it off.
- **Which version:** use GAMDL 4.0.2 or newer. Versions 4.0.0 and 4.0.1 are marked as having known problems in **Settings > Tools**, and MeedyaDL will not install them.
- **Anything else:** Go back to GAMDL 3.9.1 in **Settings > Tools > GAMDL Version Management**, and please report what happened. See [Trying GAMDL 4](tools.md#trying-gamdl-4).

#### "GAMDL backend not found"

The Python setup or GAMDL itself is damaged or missing.

- **Fix:** Open **Settings > Advanced > Setup** and press **Re-run Setup Wizard**. Your cookies, settings and downloaded files are not touched.

---

### Saving a Key on Linux

MeedyaDL can keep keys (such as your MusicKit private key) in one of two places:

- **Your desktop's keyring**, for example **GNOME Keyring** or **KWallet**. This is the normal choice, and the keyring locks your keys with a password.
- **A file in MeedyaDL's own folder**, for computers with no keyring. Only your user account can open the file, but it isn't locked with a password: programs you run, and backups of your home folder, can read it.

**If a key cannot be saved because there is no keyring**, no default keyring, or the keyring does not answer, MeedyaDL says which and asks whether to save it in a file instead. Choose **Save in a file** to do that, or **Cancel** to put the keyring right first. If your keyring does not answer, keys already in it that cannot be read stay there. To set up a keyring:

1. Install and start a keyring. GNOME and KDE Plasma normally include one; a minimal desktop or window manager may not.
2. Open your keyring app (for example **Passwords and Keys**, or **KWalletManager**) and create a default keyring if you have none.
3. Save the key again in **Settings > Advanced > API Credentials**.

**If saving a key says your keyring is locked**, unlock it and try again. If you sign in to your computer automatically, the keyring often stays locked until you type its password. If you would rather not be asked, you can use the file instead.

**If a saved key cannot be read** (for example while your computer is waiting for you to unlock it), MeedyaDL waits a short while, then carries on without what needs it and says so once in the activity log. While your computer is still not answering, it does not wait again for about two minutes, so a download is not held up at every step. Saving or removing a key still waits for you.

**Changing your mind.** **Where keys are saved**, in **Settings > Advanced > API Credentials**, shows which place is in use:

- **Use a file instead** moves your keys into the file. MeedyaDL then keeps using the file until you move them back.
- **Move keys into the keyring** moves them back.

If you chose the file because there was no keyring, or it did not answer, MeedyaDL goes back to the keyring by itself the next time it starts and finds one that is already unlocked. It moves any keys in the file into it, and tells you when it has. A key you removed while using the file is removed from the keyring too, so it does not come back. If the keyring and the file hold different copies of a key, nothing is moved: choose which copy to keep under **Where keys are saved**.

If you saved a key in an earlier version of MeedyaDL and it is gone after a restart, enter it once more.

<details>
<summary>More detail: the key file</summary>

- It is normally `~/.local/share/com.meedyasuite.meedyadl/saved-keys.json`. **Where keys are saved** shows the exact place.
- Only your user account (and the computer's administrator) can open it. It is not encrypted, so anything running as you can read it, and so can anyone who gets a copy of your home folder or of a disk that is not encrypted.
- MeedyaDL's own backups, settings exports and diagnostic reports do not include it.
- A full copy of MeedyaDL (**Export Full Copy**) that you choose to include credentials in does contain your keys, locked with the password you set for it.
- Deleting MeedyaDL's folder deletes the file and the keys in it.
- Keys saved in a keyring that isn't running, or that does not answer, when you switch to the file stay in that keyring.
- The file also lists the names (not the values) of keys you removed while using it, so that they can be removed from the keyring later.
- If MeedyaDL cannot read the file, it sets it aside under a name with `.damaged` in it, tells you in the activity log, and you need to save your keys again. **That set-aside file still holds your keys, unencrypted.** Delete it once you no longer need it. A key you had removed may still be in your keyring after this; remove it there if you want it gone.

</details>

---

### Wrapper Problems

If you use the wrapper, see [Wrapper Authentication](wrapper.md) for how to set it up.

#### "Wrapper unreachable" warning

A yellow message says MeedyaDL cannot reach the wrapper. Check that the wrapper is running, and that the addresses in **Settings > Advanced > Wrapper** are right. The yellow message stays until the wrapper can be reached on a later download, then goes away by itself. You only ever see one wrapper warning at a time.

#### "Wrong wrapper version" or "not signed in" warning

With the newer wrapper, the check before a download can say the wrapper is the wrong version for your GAMDL, that nothing is answering at the address, or that the wrapper is not signed in. Each message says which. The usual causes are a wrapper and GAMDL that were not updated together (GAMDL 4.1.2 and newer need wrapper version 1.0.0 or a newer 1.x release; GAMDL 4.1.0 and 4.1.1 need 1.0.0 only; GAMDL 3.8.2 to 4.0.2 need 0.0.2), or a version 1 wrapper on port 8080 while the address box points at port 80. [Wrapper Authentication](wrapper.md) lists which version goes with which GAMDL, and how to sign in. If a download fails with a vague "wrapper request failed" message on GAMDL 4, the same page applies.

#### Auto-Retry without Wrapper

If wrapper downloads fail often, turn on **Auto-Retry without Wrapper** in **Settings > Advanced > Wrapper**. A failed wrapper download is then queued again with the wrapper off, using your cookies. With it off, a failed item shows a **Retry without Wrapper** button so you can do this yourself.

#### Every track is skipped when the wrapper is on

If **every** track in a download is skipped for the same reason, saying it is not available, the wrapper's sign-in to Apple Music has most likely run out, even though the wrapper looks like it is running. Sign the wrapper in again: with the newer wrapper, press **Sign in to wrapper** in **Settings > Advanced > Wrapper**; with the older one, follow its own instructions. Then retry the download. [Wrapper Authentication](wrapper.md) has the details.

If only **some** tracks are skipped, those tracks are probably not offered in the format you chose. If you chose a single format with no fallback, every track can be skipped for the same reason: try again with a common format such as **AAC**, or add more formats to your [Fallback Quality](fallback-quality.md) list (see also "Some tracks skipped" earlier on this page). If a common format also skips every track, the wrapper sign-in above is the likely cause.

<details>
<summary>More detail: other reasons tracks are skipped</summary>

- **The wrapper is switched off.** Some formats, such as Lossless (ALAC), need the wrapper; which ones depends on your GAMDL version (see [Wrapper Authentication](wrapper.md)). Switch on **Use Wrapper** in **Settings > Advanced**, or choose a different format.
- **The track is not offered in that format.** Some regions have different versions of an album, and not every track has a Dolby Atmos mix. A fallback list handles this by itself.
- **The track was replaced.** Apple sometimes replaces a song, for example when it moves to another release. Look the album up in your browser to see if it has a new link.
- **Changing Download Mode does not help.** Downloads sometimes seem to start working after a setting change only because the attempt starts fresh.

</details>

#### Running the wrapper on another device

You can run the wrapper on another computer on your network, such as a Raspberry Pi, and run MeedyaDL on your Mac or PC. MeedyaDL then needs that computer's address in **Settings > Advanced > Wrapper**. If only some of the addresses point at the other computer, downloads start but fail part-way through.

Put the other computer's address in the **Wrapper Account URL** and **Wrapper m3u8 Address** fields. With the newer wrapper there is one **Wrapper URL** field instead. If an address ends in a colon and a number, keep that number unless your wrapper uses a different one. The **Wrapper Decryption Address** can stay blank: MeedyaDL works it out from the wrapper's address. [Run the wrapper on another computer](wrapper.md#run-the-wrapper-on-another-computer) has the full steps.

For example, for a wrapper at `192.168.1.50`, change `127.0.0.1` to `192.168.1.50` in each field and leave the decryption address blank.

Before each download, MeedyaDL checks every address and shows a yellow message naming any it cannot reach.

<details>
<summary>More detail: if the other computer cannot be reached</summary>

- **Check the wrapper accepts connections from other computers,** not only from the computer it runs on. Its own setup instructions say how.
- **Check that computer's firewall** lets the connections through.
- **Check every address field** points at the other computer, not just one of them.

</details>

---

### Retrying Failed or Partial Downloads

#### Retry one item

- **Queue page:** every failed item has a **Retry** button (a circular arrow). Items that used the wrapper also have **Retry without Wrapper**. Right-click a row for the same actions plus **Copy Source Link** and **Open Folder**.
- **History page:** every failed entry has a **Retry** button and a right-click menu. The old entry is kept, and the new download adds its own.

#### Retry all failed items

When any item has failed, the **History** page shows **Retry All Failed (N)** at the top, and the **Queue** page has **Retry all failed (N)** in its **More** menu. A window asks you to confirm. On the History page, repeated links are only queued once.

#### Smart retry: only the missing tracks

When you retry an album that only partly downloaded, MeedyaDL compares the tracks the album should have with the files already in its folder, and fetches only the missing ones. A 50-track box set with 3 failed tracks takes seconds.

- If **all** tracks are already there, the retry says `Nothing to retry — all N track(s) are already on disk`.
- If **some** are missing, only those are fetched. The Activity page says, for example, `Smart retry for {id}: targeting 3 of 50 track(s) — 3 URL(s) queued`.
- If the album folder has no `manifest.meedyadl` file (the first run failed too early to write one), MeedyaDL retries the whole album and keeps the files that already exist.
- The **Library** page does the same for albums you downloaded earlier. Its **Re-download** button fills only the gaps and keeps the songs already there. See [Library Scan](downloading-music.md#library-scan).

---

### App Problems

#### MeedyaDL won't open

##### macOS

Official MeedyaDL downloads are signed and checked by Apple, so macOS should open them with no warning. If you still see "can't be opened", it is almost certainly one of these:

- **An older download.** Disk images made before September 2026 were signed but not fully checked by Apple, so macOS warned about the disk image. Download the current version.
- **You built it yourself.** Builds made outside our release process are not signed, and macOS warns about them.
- **The download was cut short or changed.** Download it again.

If you are on an older download and do not want to update yet:

1. Right-click (or Control-click) the MeedyaDL app and choose **Open**.
2. In the window that appears, click **Open**.
3. If that does not work, go to **System Settings > Privacy & Security**, scroll down and click **Open Anyway** next to the MeedyaDL message.
4. You may need to do this twice the first time.

Please do not run `xattr -cr`. It strips every extra label from the app, not only the one macOS checks. Right-click and **Open** does the same job for one app and nothing more.

##### Windows

Windows SmartScreen may stop the installer or app from running.

1. When the SmartScreen window appears, click **More info**.
2. Click **Run anyway**.
3. If the installer still fails, download it again. Also check that you have Windows 10 or later.

##### Linux

MeedyaDL needs a few system libraries that some Linux systems do not have.

1. Install them. On Debian-based systems:

   ```bash
   sudo apt-get install libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev
   ```

   On other systems, use your package manager to install the matching packages (for example `webkit2gtk4.1`, `libappindicator-gtk3`, `librsvg2`).

2. For the AppImage version, make it runnable, then start it:

   ```bash
   chmod +x MeedyaDL.AppImage
   ./MeedyaDL.AppImage
   ```

#### MeedyaDL stops right after it opens

Try these in order:

1. Update to the latest version of MeedyaDL.
2. Delete the `queue.json` file from the app data folder (the folders are listed below). This clears queued and failed downloads from the last session. It does not touch your settings, cookies or finished downloads.
3. If it still won't start, delete `settings.json` from the same folder. MeedyaDL makes a new one with default settings.

| System | App data folder |
| --- | --- |
| macOS | `~/Library/Application Support/com.meedyasuite.meedyadl/` |
| Windows | `%APPDATA%/com.meedyasuite.meedyadl/` |
| Linux | `~/.local/share/com.meedyasuite.meedyadl/` |

#### Settings not saving

Your changes are gone after you restart.

- **Cause:** MeedyaDL cannot write to its app data folder (the table above).
- **Fix:** Make sure your user account can write to that folder. If that does not help, delete `settings.json` there to go back to the defaults.

#### Write errors in the temp folder

Downloads fail with a permission error about a temporary or working folder.

- **Fix:** MeedyaDL uses a temporary folder named `MeedyaDL` inside your system's temp folder. If you still see write errors, open **Settings > Tools**, and make sure the **Temp Directory** is a place you can write to. Clear it to go back to the default.

#### Cloud drives and network folders

If the app seems slow, or you see "Output directory timed out" while saving to a cloud drive:

- **Cause:** The output folder is on a cloud or network drive that is disconnected or slow to answer.
- **What MeedyaDL does:** Before a download starts, it checks that it can write to the output folder (waiting up to 5 seconds), so a stuck drive does not freeze the window.
- **Fix:**
  1. Check that the drive is connected and working.
  2. Download to a folder on your own computer, then move the files to the cloud drive.
  3. If the drive is gone for good, change the folder in **Settings > General > Output**.

#### No output files, though the download looked fine

If a download seems to finish but MeedyaDL says "no output files":

- **Fix:** Update to the latest version. If it still happens, check that the output folder's path has no unusual characters and that you can write to it.

---

### A Feature Says It Is "Temporarily Unavailable"

You may sometimes see a notice at the top of the app that a feature is temporarily unavailable.

**This is on purpose. It is not a problem with your computer or your install.** Now and then we pause a feature for everyone at short notice, for example while we look into a change on the service it uses. The app shows a notice so the feature does not just vanish.

- **You don't need to do anything.** Reinstalling, changing settings or refreshing cookies will not bring it back sooner. It returns by itself.
- **The rest of the app keeps working.** Only the named feature is paused.
- **If the notice has extra text,** it comes from us and usually says why, or when to expect it back.
- **Being offline never causes this.** If MeedyaDL can't check in, it keeps what it last knew.

If a whole download service is paused, MeedyaDL does not start new downloads for it and shows you the reason. A download already running finishes normally, and other services are not affected.

If a notice has been showing for a long time, check [GitHub Releases](https://github.com/MWBMPartners/MeedyaDL/releases) for an app update.

---

### Notifications Don't Appear

Messages appear inside MeedyaDL, and your computer also shows them as system notifications when the settings in **Settings > General > Notifications** allow it.

The exception is **Notification Style: System only**. There, success and other plain messages are sent to your computer instead of being shown in the app, and if your computer blocks them, MeedyaDL cannot tell, so they are lost. Errors and warnings still show in the app. If you are missing messages, choose **System and in-app**.

Check these first:

- **System Notifications** is on, and **Notification Style** is not **In-app only**.
- **Show System Notifications**: by default a system notification is shown only while MeedyaDL is not in front (behind another app, minimised or hidden in the tray) or while your pointer is on another screen. While you are looking at MeedyaDL, the message appears inside the app only. **Only when the pointer is on another screen** never shows one if you have a single screen.
- **Which Messages**: by default only important messages (downloads finishing or failing, the queue finishing, a copied link, a shut-down warning, an app update) become system notifications.
- The switch for that kind of event (for example **A Download Finished**) is on.
- You pressed **Save Changes**. The app acts on saved settings.

Then press **Send Test Notification**. If the test does not appear, the setting to change is on your computer:

- **macOS:** open **System Settings > Notifications > MeedyaDL** and allow notifications. Check that a Focus mode (such as Do Not Disturb) is not on. A development build of MeedyaDL shows its notifications as **Terminal**, so look under Terminal instead.
- **Windows:** open the Windows Settings app, go to **System**, then **Notifications**. Make sure notifications are on, and on for MeedyaDL, and that **Do not disturb** is off.
- **Linux:** notifications are shown by your desktop's notification service. Most desktops (GNOME, KDE Plasma, Cinnamon, XFCE) run one for you. A minimal window manager may not, so install and start one (for example `dunst` or `mako`). Also check your desktop's own notification settings and any do-not-disturb mode.

<details>
<summary>More detail: checking what MeedyaDL thinks your system is</summary>

**Settings > Advanced > Diagnostics** shows which system MeedyaDL thinks it is on and whether it is a development build. On Windows it also shows the name your notifications are listed under. A copy run straight from a build folder has its notifications listed under PowerShell instead.

</details>

---

## The Activity Page and Log Files

### Reading the Activity page

The **Activity** page (sidebar, or Cmd/Ctrl + K) lists what MeedyaDL does, as it happens. Lines marked `[System]` are about the app itself. Others belong to a download.

- **Auto-scroll** is on by default, so the page follows new lines. If you scroll up to read earlier lines, the switch turns itself off so your place is kept. Turn it back on to jump to the bottom.
- The page holds up to **10,000 lines** per session. Older lines are dropped from the view but are kept in the log files (see below).
- When a download starts, the page says how it signs in: **"Authentication: Wrapper (…)"** or **"Authentication: Cookie-based (no wrapper)"**. This is normal. If a download fails with a sign-in error and the line says cookies, refresh your cookies. If it says wrapper, check that the wrapper is running.
- Turn on **Verbose Activity Log** in **Settings > Advanced** for extra detail. This is the best first step when a problem is about tags or formats. On a full (Stable) release it turns itself off every time you restart MeedyaDL, so you need to turn it on again each time. On Alpha, Beta and Release Candidate builds (the version has `-alpha`, `-beta` or `-rc` in it), it stays on.

### Saving the log

The **More** menu at the top of the Activity page has three actions:

| Menu item | What it does | When to use it |
| --- | --- | --- |
| **Export the lines shown** | Saves the lines you can see now. Any search or filter you set is applied. | Sharing a small part of the log. |
| **Export the full log (last 3 days)** | Saves the complete record of the last three days from your disk. | Bug reports. It includes lines that are no longer on screen, and every detailed line even if the Verbose filter is off. |
| **Open the logs folder** | Opens the folder with the log files. | Attaching the files to a bug report. |

To save what you see: open **More**, choose **Export the lines shown**, then pick where to save. The file name includes the date and time, for example `MeedyaDL-activity-log_2026-04-22_14h05m.log`. It is plain text, one entry per line. To save the whole list, first clear the search box and tick all the category filters (System, Download, Verbose).

### Log File Locations

MeedyaDL keeps its log files in a `logs` folder inside the app data folder:

| System | Log folder |
| --- | --- |
| macOS | `~/Library/Application Support/com.meedyasuite.meedyadl/logs/` |
| Windows | `%APPDATA%/com.meedyasuite.meedyadl/logs/` |
| Linux | `~/.local/share/com.meedyasuite.meedyadl/logs/` |

The easiest way to get there is **Open the logs folder** in the Activity page's **More** menu.

You can keep the activity log files somewhere else, for example on an external drive, in **Settings > Advanced > Diagnostics > On-disk activity log location**. Click **Browse…** to pick a folder, or **Reset** to go back to the default. The change applies the next time you start MeedyaDL. If the folder can't be written to, MeedyaDL uses the default instead.

<details>
<summary>More detail: what each log file holds and how long it is kept</summary>

| File name | What it holds | Kept for |
| --- | --- | --- |
| `meedyadl.YYYY-MM-DD.log` | The app's own detailed log. | 7 days |
| `activity-YYYY-MM-DD.log` | Everything shown on the Activity page, including lines trimmed from the on-screen list and every detailed line. | 7 days |
| `session-YYYY-MM-DD.log` | An older record of lines that were trimmed from the on-screen list. Mostly replaced by the `activity-` files. | 30 days |

A busy day usually writes under 5 MB. The `meedyadl.*` and `session-*` files always stay in the default folder, even if you move the activity log.

Entries in the app's own log start with a time, a level and a name. Levels, from most to least serious:

| Level | Meaning |
| --- | --- |
| **ERROR** | Something failed. Look here first. |
| **WARN** | A possible problem. The step may still have worked. |
| **INFO** | Normal progress, such as a download starting or finishing. |
| **DEBUG** | Fine detail for troubleshooting. Only shown when detailed logging is on. |

When you look for a problem, search for **ERROR** first. The time on the line tells you which download it belongs to, and the lines just before it show what the app was doing.

</details>

<details>
<summary>More detail: turning on detailed logging when you start the app</summary>

MeedyaDL writes only normal (INFO) detail to its log files. To get more, set the `RUST_LOG` environment variable to `debug` before you start the app:

**macOS / Linux (Terminal):**

```bash
RUST_LOG=debug /path/to/MeedyaDL
```

**Windows (Command Prompt):**

```batch
set RUST_LOG=debug
MeedyaDL.exe
```

**Windows (PowerShell):**

```powershell
$env:RUST_LOG="debug"
.\MeedyaDL.exe
```

This makes the log files grow quickly, so only use it while troubleshooting. Start the app normally afterwards to go back to normal detail. It is separate from the **Verbose Activity Log** switch, which only affects the Activity page.

</details>

---

## Crash Reports

If MeedyaDL crashes or hits an unexpected error, it saves a short report on your computer. It contains the error message, technical details, the app version and your system type. Reports are named `crash-YYYYMMDD-HHMMSS.json` and are deleted after 30 days.

| System | Crash report folder |
| --- | --- |
| macOS | `~/Library/Application Support/com.meedyasuite.meedyadl/crashes/` |
| Windows | `%APPDATA%/com.meedyasuite.meedyadl/crashes/` |
| Linux | `~/.local/share/com.meedyasuite.meedyadl/crashes/` |

### Anonymous Crash Reporting (Optional)

You can choose to send crash reports to help improve MeedyaDL. They include the error message, technical details, app version and your system type. They never include personal details, download history or account information. This is off unless you say yes.

MeedyaDL asks you once, in a **Help Improve MeedyaDL** window: **Yes, send crash reports** or **No thanks**. Closing the window counts as No thanks. Your answer is remembered, so you are not asked again. If MeedyaDL could not save your answer, it tells you and asks again next time. You can change your mind any time with the **Send Anonymous Crash Reports** switch in **Settings > Advanced > Error Reporting**. The change applies after you restart MeedyaDL.

### Reporting a Crash via GitHub Issues

You can send a crash to the developers from inside MeedyaDL. This opens a ready-filled GitHub issue in your browser. You need a [GitHub account](https://github.com/signup).

1. Go to **Settings > Advanced > Error Reporting**.
2. Recent crash reports are listed under the crash reporting switch, each with its date, time and a short summary.
3. Click **Report** next to the one you want to send.
4. A preview shows exactly what will be included: the error message, technical details, app version, operating system and time. Check you are happy to share it.
5. Click **Open GitHub Issue**. Your browser opens a ready-filled issue.
6. Add anything else that helps, such as what you were doing, then click **Submit new issue**.

Good to know:

- No personal details, download history, cookies or account information are included.
- Very long technical details are shortened automatically so they fit in the link.
- Use **Delete** in the same list to remove reports you no longer need.

---

## Reporting a Bug

If your problem is not covered here, or the fixes did not work, please report it:

1. **Note the app version.** It is in **Help > About**.
2. **Copy the relevant log lines.** Use **Export the full log (last 3 days)** (see above) and copy the ERROR lines with the lines around them. If you can, turn on **Verbose Activity Log**, repeat the problem, and include the extra lines.
3. **Write down the steps.** Say what you did, the link you used, and the quality settings you had chosen.
4. **Open an issue on the GitHub page.** Include the app version, your operating system and version, the log lines and your steps. The more detail you give, the faster it can be fixed.

---

## Related Topics

- [Cookie Management](cookie-management.md) — Fixing sign-in and cookie problems
- [Wrapper Authentication](wrapper.md) — Setting up and fixing the wrapper
- [Quality Settings](quality-settings.md) — Understanding quality and format options
- [Fallback Quality](fallback-quality.md) — Setting up automatic fallback
- [FAQ](faq.md) — Frequently asked questions
- [Getting Started](getting-started.md) — First setup

---

[Back to Help Index](index.md)
