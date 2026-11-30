<!--
  MeedyaDL Help Documentation
  Copyright (c) 2024-2026 MeedyaSuite
  Licensed under the MIT License. See LICENSE file in the project root for details.
-->

# Metadata Mapping Reference

This page lists the information MeedyaDL saves inside your downloaded music files. It helps if you use a tag editor or music library program (such as MusicBrainz Picard, beets, Mp3tag or foobar2000), or if you write your own scripts to read the files.

If you only want to listen to your music, you do not need this page. Your files already show the usual title, artist, album and cover art in every player. See [Lyrics and Metadata](lyrics-and-metadata.md) for the everyday overview.

---

## Table of Contents

1. [How metadata gets written](#how-metadata-gets-written)
2. [Tag namespaces](#tag-namespaces)
3. [How to inspect tags on disk](#how-to-inspect-tags-on-disk)
4. [Standard M4A/MP4 atoms](#standard-m4amp4-atoms)
5. [Apple ID atoms](#apple-id-atoms)
6. [iTunes freeform atoms](#itunes-freeform-atoms)
7. [MeedyaMeta freeform atoms](#meedyameta-freeform-atoms)
8. [Per-format support](#per-format-support)
9. [Where the information comes from](#where-the-information-comes-from)

---

## How metadata gets written

Each song is tagged in two stages:

1. **During the download**, the standard tags are written: title, artist, album, track number, cover art, lyrics and so on.
2. **After the download**, MeedyaDL adds extra detail from Apple Music, such as the record label, barcode, release date, composer, ISRC code, whether a track is Apple Digital Master, and more. It also adds details it works out itself, such as the surround layout or loudness.

MeedyaDL only **adds or updates** tags. It never wipes out the tags a file already has.

If you use **Companion Downloads** for extra formats, each extra copy gets the details of its own format. Those details are written only to the files that extra download added, never to your main files or to older files in the same folder.

A few tags depend on the file itself:

- **Codec-specific:** a lossless flag (ALAC only) and a spatial-audio type (Atmos only).
- **Always added:** where the file came from, how it was encoded, the media type and whether a track is a medley.
- **Surround layout:** worked out from the audio file itself.

---

## Tag namespaces

Every extra ("freeform") tag MeedyaDL writes lives in one of two groups:

| Group | Full name | What it is for |
|---|---|---|
| `itunes` | `com.apple.iTunes` | **Works with other programs.** iTunes, Music, and most other players and tag editors understand it. Use it for anything other software should read. |
| `meedya` | `MeedyaMeta` | **Marked as MeedyaDL's.** It can never clash with iTunes or other tools. Use it when you want to know the data came from MeedyaDL, for example to filter a mixed library. |

Many fields are written to **both** groups, often under a slightly different name in each. Some are written to only one. The tables below show exactly which names are used. Names are written exactly as shown, including capital letters. Whether another program shows a particular name depends on that program.

---

## How to inspect tags on disk

### Quick check (any system)

```bash
ffprobe -loglevel quiet -show_format -show_streams "song.m4a" | grep -i "tag\|metadata"
```

### Full dump of the extra tags

```bash
# Needs mp4info (part of mp4v2 / gpac)
mp4info "song.m4a"

# Or AtomicParsley (macOS / Linux)
AtomicParsley "song.m4a" -T
```

### With a tag editor

Open the file in MusicBrainz Picard, beets or Mp3tag and look at the full tag list. Standard tags show under their usual names. The iTunes group shows as `com.apple.iTunes`. MeedyaDL's own tags show under `MeedyaMeta`.

### With a script (Python)

```python
from mutagen.mp4 import MP4

f = MP4("song.m4a")
for key, value in f.tags.items():
    print(f"{key!r}: {value!r}")
```

Look for keys that begin with `----:com.apple.iTunes:` (iTunes tags) and `----:MeedyaMeta:` (MeedyaDL tags).

---

## Standard M4A/MP4 atoms

These are the ordinary tags every player knows. They are written during the download. MeedyaDL leaves them alone, with a few exceptions: it corrects the album artist to the full name Apple Music gives for the album, adds word-timed lyrics when Enhanced LRC is on, and adds cover art to music videos.

<details>
<summary>More detail: the standard tag list</summary>

| Atom | Name | Type | Notes |
|---|---|---|---|
| `©nam` | Title | text | Track title |
| `©ART` | Artist | text | Track artist |
| `aART` | Album Artist | text | Album-level artist |
| `©alb` | Album | text | Album title |
| `©gen` | Genre (custom) | text | Free-text genre |
| `gnre` | Genre (ID3v1) | number | Old-style numeric genre code |
| `©day` | Year/Date | text | Release year or full date |
| `©wrt` | Composer | text | Composer name |
| `trkn` | Track number | number pair | (this track, total tracks) |
| `disk` | Disc number | number pair | (this disc, total discs) |
| `covr` | Cover artwork | image | Embedded JPEG or PNG |
| `tmpo` | BPM | number | Beats per minute. MeedyaDL does not write this yet. |
| `cpil` | Compilation flag | yes/no | Marks a compilation |
| `©lyr` | Lyrics | text | Embedded lyrics (Enhanced LRC when available) |
| `pgap` | Gapless | yes/no | Gapless-playback hint |
| `rtng` | Content rating | number | 0 = none, 2 = clean, 4 = explicit |
| `stik` | Media kind | number | 1 = movie, 6 = music video, and so on |

</details>

---

## Apple ID atoms

These are Apple's own number codes, saved in each file. They let you match a file to its entry in Apple Music or the iTunes Store.

<details>
<summary>More detail: the Apple ID atoms</summary>

| Atom | Name | Example | Notes |
|---|---|---|---|
| `cnID` | Song ID | `1649434005` | The track's Apple Music number |
| `cmID` | Composer ID | `429153007` | The composer's number |
| `atID` | Artist ID | `159260351` | The artist's number. Use it in `https://music.apple.com/{storefront}/artist/{atID}` for the artist's page. |
| `plID` | Album ID | `6750434` | The album's number |
| `geID` | Genre ID | `21` (Rock) | Apple's genre number |
| `sfID` | Storefront ID | `143444` (UK) | The number of the store country the track came from |
| `akID` | Account kind | `1` | Kind of audio |

Some of these numbers are also saved under friendlier names, for tools that do not read Apple's four-letter codes: `MeedyaMeta:AppleSongID`, `MeedyaMeta:AppleMusicSongId`, `MeedyaMeta:AppleArtistID` and `MeedyaMeta:AppleMusicAlbumId`.

</details>

---

## iTunes freeform atoms

These are written under `com.apple.iTunes:`, the group most other programs look in. The tables in this section and the next list the tags MeedyaDL writes into music (`.m4a`) files. A tag from Apple Music is written only when Apple Music sends a value for it.

<details>
<summary>More detail: album-level iTunes tags</summary>

The same value is written on every track of the album, except where a track has its own value (see below).

| Atom | What it holds | Also written under MeedyaMeta as |
|---|---|---|
| `AlbumAdvisory` | Album content rating (explicit or clean) | `AlbumContentRating` |
| `ArtistID` | The artist's Apple number | `AppleArtistID` |
| `ArtistName` | Album artist name | `AlbumArtistName` |
| `Genre` | The album's main genre | `AlbumGenre` |
| `UPC` and `Barcode` | The album's barcode | `AppleUPC` |
| `Label` | Record label | `RecordLabel` |
| `Copyright` | Copyright line | `Copyright` |
| `ReleaseDate` | Release date | `AlbumReleaseDate` |
| `IsCompilation` | Whether it is a compilation (`true` or `false`) | `IsCompilation` |
| `IsSingle` | Whether it is a single (`true` or `false`) | `IsSingle` |
| `IsComplete` | Whether the album is complete (`true` or `false`) | `IsComplete` |
| `IsAppleDigitalMaster` | Whether the album is marked as mastered for Apple's service (`true` or `false`) | `IsAppleDigitalMaster` |
| `TrackCount` | Number of tracks | `TrackCount` |
| `EditorialNotes` | Apple's write-up of the album | `EditorialNotes` |

</details>

<details>
<summary>More detail: track-level iTunes tags</summary>

Each track gets its own values. They are matched to the right file by track and disc number. Where a name also appears in the album table (`ArtistID`, `Genre`, `ReleaseDate`, `IsAppleDigitalMaster`), the file holds the track's value if Apple Music sends one, and the album's value otherwise.

| Atom | What it holds | Also written under MeedyaMeta as |
|---|---|---|
| `ISRC` | The track's ISRC code | `ISRC` |
| `iTunesAdvisory` | Track content rating (explicit or clean) | `ContentRating` |
| `ArtistID` | The artist's Apple number | `AppleArtistID` |
| `CatalogID` | The track's Apple Music number | `AppleSongID` |
| `IsAppleDigitalMaster` | Whether it is an Apple Digital Master (`true` or `false`) | `IsAppleDigitalMaster` |
| `ReleaseDate` | Release date | `TrackReleaseDate` |
| `Composer` | Composer name | `Composer` |
| `Genre` | Genres, separated by commas | `Genres` |

</details>

---

## MeedyaMeta freeform atoms

This is MeedyaDL's own group. Many of the tags above are also written here, under the names in the last column of those tables. The tags below exist only here, or need more explanation.

<details>
<summary>More detail: tags that only exist under MeedyaMeta</summary>

| Atom | What it records |
|---|---|
| `MeedyaMeta:AudioTraits` | The track's audio traits, separated by commas, for example `atmos, lossless, lossy-stereo` |
| `MeedyaMeta:DurationMs` | The track's length in milliseconds |
| `MeedyaMeta:HasLyrics` | Whether lyrics exist (`true` or `false`) |
| `MeedyaMeta:PlayParamsID` | Apple's play number for the track |
| `MeedyaMeta:AppleMusicURL` | Link to the track on Apple Music |
| `MeedyaMeta:PreviewURL` | Link to the 30-second preview |
| `MeedyaMeta:MotionArtworkSquareURL` | Link to the square animated cover, when the album has one |
| `MeedyaMeta:MotionArtworkTallURL` | Link to the tall animated cover, when the album has one |
| `MeedyaMeta:SourceStore` | Where the file came from. Always "Apple Music". (Also written as `com.apple.iTunes:SourceStore`.) |
| `MeedyaMeta:LastModified` | The date the service last updated this release, as it stood when the file was downloaded, in UTC (for example `2026-11-17T04:12:35Z`). Written when you download an album, or songs from one album, into the files that download saved (and their extra-format copies), not into older files already in the folder. Each file carries the date of its own album, including when one download covers several albums (for example a whole artist), whether those albums share one folder or each has its own: files are matched to their album by their song number, and a file that cannot be matched is left without a date rather than given the wrong one. Songs a download saves into the other albums' folders get their album's tags and date too, but not the file renaming or the extra lyrics files the main album's folder gets. Songs already in a folder from an earlier download are left alone, including ones the download skipped because they were already there. (Also written, with the same value, as `com.apple.iTunes:AlbumLastModified`.) MeedyaDL's check for changed albums on the Library page uses the album's download record, not this tag. |
| `MeedyaMeta:AppleMusicAlbumId` | The album's current Apple Music number, as Apple Music gave it when the file was downloaded. Written into the same files as the last-updated date, each from its own album. |
| `MeedyaMeta:AppleMusicFormerAlbumIds` | The numbers the album had before, several values in one tag. Kept and added to on each download, never removed: if the album's number changes, the old one moves here. Appears only once Apple Music has sent an earlier number or the album's number has changed. |
| `MeedyaMeta:AppleMusicSongId` | The song's current Apple Music number. It normally holds the same value as `MeedyaMeta:AppleSongID`, which is still written as before. Written only when the song is known. |
| `MeedyaMeta:AppleMusicFormerSongIds` | The numbers the song had before, kept and added to on each download, never removed. Appears when Apple Music sends an earlier number for the song, or when the song's number changes (the old number then moves here). |
| `MeedyaMeta:SpatialAudioCodec` | The spatial format (Dolby Atmos, Dolby Digital or binaural), worked out from the audio file |
| `MeedyaMeta:SpatialType`, `isBinaural`, `isDownmix` | The same quality marks as in the `com.apple.iTunes` group: written to both groups |
| `MeedyaMeta:<Service>Url` (for example `MeedyaMeta:SpotifyUrl`, `MeedyaMeta:TidalUrl`, `MeedyaMeta:YoutubeMusicUrl`) | Where the album can be found on another music service, one tag for each service that has a match. Written only when you turn on the song.link links option in **Settings > Metadata** and have an access key. |

</details>

<details>
<summary>More detail: tags that only exist under iTunes</summary>

A few tags are written only as `com.apple.iTunes:*`, with no MeedyaMeta copy:

| Atom | What it records |
|---|---|
| `com.apple.iTunes:isLossless` | `Y` on lossless (ALAC) files |
| `com.apple.iTunes:EncodeSource` | Always "Web" |
| `com.apple.iTunes:iTunesMediaType` | Always "Music" |
| `com.apple.iTunes:isMedley` | `Y`, only when the title contains "Medley" |
| `com.apple.iTunes:Country`, `DiscCount`, `iTunesTrackURL` | The store country, the number of discs and the iTunes link for the track, taken from the country store in the link you downloaded (the United States store only if that store gives nothing) |
| `com.apple.iTunes:subtitles-srt`, `subtitles-vtt` | The subtitle text. Only when subtitle embedding is turned on. |
| `com.apple.iTunes:ChannelConfig` | The speaker layout, for example `5.1.4` or `7.1` |
| `com.apple.iTunes:replaygain_track_gain`, `replaygain_track_peak`, `replaygain_album_gain`, `replaygain_album_peak` | Loudness values. Only when ReplayGain is turned on. |
| `com.apple.iTunes:Acoustid Fingerprint` and `Acoustid Id` | A sound fingerprint and the matching AcoustID recording ID. Only when AcoustID is turned on. |

</details>

---

## Per-format support

MeedyaDL downloads are M4A (music) and M4V or MP4 (music videos). The table shows how well each tag type is supported if your files are converted to another format.

<details>
<summary>More detail: support by file format</summary>

| Kind of tag | M4A / M4V | FLAC | MP3 | OGG / Opus |
|---|---|---|---|---|
| Standard tags (title, artist, album and so on) | Yes | Yes | Yes | Yes |
| Cover artwork | Yes | Yes | Yes | Yes |
| iTunes freeform tags | Yes | Partly | Partly | Partly |
| `MeedyaMeta:*` tags | Yes | Yes | Yes | Yes |
| ReplayGain | Yes | Yes | Yes | Yes |
| BPM | Not written yet | Not written yet | Not written yet | Not written yet |
| Enhanced LRC lyrics | Yes | Text only | Text only | Text only |

"Text only" means the lyrics are kept but most players will not show the word-by-word timing.

</details>

---

## Where the information comes from

| Source | What it gives you |
|---|---|
| **The download itself** | The standard tags, Apple's number codes and the cover art |
| **Apple's public iTunes information** | Country, number of discs and the iTunes link, from the country store in your link. Collected first. |
| **Apple Music catalogue** | The richer detail: editorial notes, audio traits, content rating, Apple Digital Master flag, label, copyright, release date, composer, length, lyrics flag, previews and genres. It needs your MusicKit details for the extras (see [Animated Artwork](animated-artwork.md)). |
| **MusicBrainz** (optional) | Another way to find the music videos for your songs, used by **Music Video Companions**. On its own it adds nothing to your files. Turn it on in **Settings > Codec & Resolution > Video Quality**. |
| **song.link** (optional) | Links to the album on other services. Turn it on in **Settings > Metadata**. It needs an access key, which you apply for through [Odesli's help pages](https://odesli.co/help). Free public access closed in 2026. |
| **AcoustID** (optional) | A sound fingerprint and recording ID. Turn it on in **Settings > Metadata**. |
| **Your own computer** | The surround layout, spatial format and loudness, worked out from the audio file |

---

## See also

- [Lyrics and Metadata](lyrics-and-metadata.md) — the everyday overview of tags and lyrics
- [Quality Settings](quality-settings.md) — codec choices affect which audio-trait tags are written
