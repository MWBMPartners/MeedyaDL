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
8. [Older names](#older-names)
9. [Per-format support](#per-format-support)
10. [Where the information comes from](#where-the-information-comes-from)

---

## How metadata gets written

Each song is tagged in two stages:

1. **During the download**, the standard tags are written: title, artist, album, track number, cover art, lyrics and so on.
2. **After the download**, MeedyaDL adds extra detail from Apple Music and the iTunes Store, such as the record label, barcode, release date, composer, ISRC code, whether a track is Apple Digital Master, and more. It also adds details it works out itself, such as the surround layout or loudness.

MeedyaDL only **adds or updates** tags. It never wipes out the tags a file already has. Standard details another program put in a file (album artist, composer, genre, copyright and the like) are kept, unless you turn on **Replace details set by other programs** under **Settings > Advanced > Saving Changes to Files**.

Every change is made on a copy of the file, which takes the file's place only once it has been checked. If a change cannot be saved, the file is left as it was and the download finishes with warnings. See [Troubleshooting](troubleshooting.md).

If you use **Companion Downloads** for extra formats, each extra copy gets the details of its own format. Those details are written only to the files that extra download added, never to your main files or to older files in the same folder.

A few tags depend on the file itself:

- **Codec-specific:** a lossless flag (ALAC only), a spatial-audio type (Dolby Atmos and Dolby Digital) and binaural or downmix marks.
- **Only for a song matched with the Apple Music catalogue:** where the file came from, how it was encoded, the media type and whether a track is a medley.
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

These are the ordinary tags every player knows. Most are written during the download. MeedyaDL gives some of them a value **only when the file has none** (or replaces them, if you turned that on in Settings), adds word-timed lyrics when Enhanced LRC is on, and adds cover art to music videos.

<details>
<summary>More detail: the standard tag list</summary>

| Atom | Name | Type | Notes |
|---|---|---|---|
| `©nam` | Title | text | Track title |
| `©ART` | Artist | text | Track artist |
| `aART` | Album Artist | text | Album-level artist. MeedyaDL can fill it with the full name Apple Music gives for the album. |
| `©alb` | Album | text | Album title |
| `©gen` | Genre (custom) | text | Free-text genre. Filled if empty. |
| `gnre` | Genre (ID3v1) | number | Old-style numeric genre code |
| `©day` | Year/Date | text | Release year or full date. Filled if empty. |
| `©wrt` | Composer | text | Composer name. Filled if empty. |
| `cprt` | Copyright | text | Copyright line. Filled if empty. |
| `trkn` | Track number | number pair | (this track, total tracks) |
| `disk` | Disc number | number pair | (this disc, total discs). The total is filled if empty. |
| `covr` | Cover artwork | image | Embedded JPEG or PNG |
| `tmpo` | BPM | number | Beats per minute. Not active yet: MeedyaDL does not write this tag at the moment. |
| `cpil` | Compilation flag | yes/no | Marks a compilation. Filled if empty. |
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

Some of these numbers are also saved under friendlier names, for tools that do not read Apple's four-letter codes: `MeedyaMeta:AppleMusicSongId`, `MeedyaMeta:AppleMusicArtistId` and `MeedyaMeta:AppleMusicAlbumId`, and the iTunes Store's own numbers as `MeedyaMeta:iTunesSongId`, `MeedyaMeta:iTunesAlbumId` and `MeedyaMeta:iTunesArtistId`.

</details>

---

## iTunes freeform atoms

These are written under `com.apple.iTunes:`, the group most other programs look in. The tables in this section and the next list the tags MeedyaDL writes into music (`.m4a`) files. A tag from Apple Music is written only when Apple Music sends a value for it, and only for a file matched with the Apple Music catalogue.

<details>
<summary>More detail: album-level tags</summary>

The same value is written on every track of the album.

| iTunes atom | What it holds | Also written under MeedyaMeta as |
|---|---|---|
| `com.apple.iTunes:AlbumAdvisory` | Album content rating (explicit or clean) | `AppleMusicAlbumContentRating` |
| `com.apple.iTunes:AlbumArtistID` | The album artist's Apple number | `AppleMusicAlbumArtistId` |
| (none) | Album artist name | `AppleMusicAlbumArtistName` |
| `com.apple.iTunes:AlbumGenre` | The album's genres | `AppleMusicAlbumGenre` |
| `com.apple.iTunes:UPC` and `com.apple.iTunes:BARCODE` | The album's barcode | `AppleMusicUPC` |
| `com.apple.iTunes:LABEL` | Record label | `AppleMusicRecordLabel` |
| `com.apple.iTunes:COPYRIGHT` | Copyright line | `AppleMusicCopyright` |
| `com.apple.iTunes:AlbumReleaseDate` | Release date | `AppleMusicAlbumReleaseDate` |
| `com.apple.iTunes:COMPILATION` | Whether it is a compilation (`true` or `false`) | `AppleMusicIsCompilation` |
| `com.apple.iTunes:AlbumIsSingle` | Whether it is a single (`true` or `false`) | `AppleMusicIsSingle` |
| `com.apple.iTunes:AlbumIsComplete` | Whether the album is complete (`true` or `false`) | `AppleMusicIsComplete` |
| `com.apple.iTunes:AlbumMasteredForItunes` | Whether the album is marked as mastered for Apple's service (`true` or `false`) | `AppleMusicMasteredForItunes` |
| `com.apple.iTunes:AlbumTrackCount` and `com.apple.iTunes:TOTALTRACKS` | Number of tracks | `AppleMusicTrackCount` |
| `com.apple.iTunes:AlbumEditorialNote` | Apple's write-up of the album | `AppleMusicEditorialNote` |
| `com.apple.iTunes:MotionArtURL` | Link to the square animated cover, when the album has one | `AppleMusicMotionArtURL` |
| `com.apple.iTunes:MotionArtPortraitURL` | Link to the tall animated cover, when the album has one | `AppleMusicMotionArtPortraitURL` |

</details>

<details>
<summary>More detail: track-level tags</summary>

Each track gets its own values. They are matched to the right file by track and disc number.

| iTunes atom | What it holds | Also written under MeedyaMeta as |
|---|---|---|
| `com.apple.iTunes:ISRC` | The track's ISRC code | (none) |
| `com.apple.iTunes:iTunesAdvisory` | Track content rating (explicit or clean) | `AppleMusicContentRating` |
| `com.apple.iTunes:iTunesArtistID` | The artist's Apple number | `AppleMusicArtistId` |
| `com.apple.iTunes:iTunesCatalogID` and `com.apple.iTunes:StoreID/AppleMusic` | The track's Apple Music number | (see `AppleMusicSongId` below) |
| `com.apple.iTunes:AppleDigitalMaster` | Whether it is an Apple Digital Master (`true` or `false`) | `AppleMusicDigitalMaster` |
| `com.apple.iTunes:ReleaseDate` | Release date | `AppleMusicReleaseDate` |
| `com.apple.iTunes:Composer` | Composer name | `AppleMusicComposerName` |
| `com.apple.iTunes:Genre` | Genres, separated by commas | `AppleMusicGenres` |
| `com.apple.iTunes:DurationMs` | The track's length in milliseconds | `AppleMusicDurationMs` |
| `com.apple.iTunes:HasLyrics` | Whether lyrics exist (`true` or `false`) | `AppleMusicHasLyrics` |
| `com.apple.iTunes:PlayParamsId` | Apple's play number for the track | `AppleMusicPlayParamsId` |
| `com.apple.iTunes:TrackUrl` | Link to the track on Apple Music | `AppleMusicTrackUrl` |
| `com.apple.iTunes:PreviewUrl` | Link to the 30-second preview | `AppleMusicPreviewUrl` |
| (none) | The track's audio traits, separated by commas, for example `atmos, lossless, lossy-stereo` | `AppleMusicAudioTraits` |

</details>

<details>
<summary>More detail: iTunes Store tags</summary>

Taken from the country store in the link you downloaded (the United States store only if that store gives nothing), for each song that store lists.

| iTunes atom | What it holds | Also written under MeedyaMeta as |
|---|---|---|
| `com.apple.iTunes:Country` | The store country | `iTunesCountry` |
| `com.apple.iTunes:DiscCount` | The number of discs | `iTunesDiscCount` |
| `com.apple.iTunes:iTunesTrackURL` | The iTunes link for the track | `iTunesTrackUrl` |
| (none) | The store's numbers for the song, album and artist | `iTunesSongId`, `iTunesAlbumId`, `iTunesArtistId` |
| (none) | Earlier store numbers, kept if the number changes | `iTunesFormerSongIds`, `iTunesFormerAlbumIds` |

</details>

---

## MeedyaMeta freeform atoms

This is MeedyaDL's own group. Many of the tags above are also written here, under the names in the last column of those tables. The tags below exist only here, or need more explanation.

<details>
<summary>More detail: dates, numbers, source and links</summary>

| Atom | What it records |
|---|---|
| `MeedyaMeta:SourceStore` | Where the file came from: "Apple Music". Written only for a song matched with the Apple Music catalogue. (Also written as `com.apple.iTunes:SourceStore`.) |
| `MeedyaMeta:LastModified` | The date the service last updated this release, as it stood when the file was downloaded, in UTC (for example `2026-11-17T04:12:35Z`). Written when you download an album, or songs from one album, into the files that download saved (and their extra-format copies), not into older files already in the folder. Each file carries the date of its own album, including when one download covers several albums (for example a whole artist), whether those albums share one folder or each has its own: files are matched to their album by their song number, and a file that cannot be matched is left without a date rather than given the wrong one. Songs a download saves into the other albums' folders get their album's tags and date too, but not the file renaming or the extra lyrics files the main album's folder gets. Songs already in a folder from an earlier download are left alone, including ones the download skipped because they were already there. (Also written, with the same value, as `com.apple.iTunes:AlbumLastModified`.) MeedyaDL's check for changed albums on the Library page uses the album's download record, not this tag. |
| `MeedyaMeta:AppleMusicAlbumId` | The album's current Apple Music number, as Apple Music gave it when the file was downloaded. Written into the same files as the last-updated date, each from its own album. |
| `MeedyaMeta:AppleMusicFormerAlbumIds` | The numbers the album had before, several values in one tag. Kept and added to on each download, never removed: if the album's number changes, the old one moves here. Appears only once Apple Music has sent an earlier number or the album's number has changed. |
| `MeedyaMeta:AppleMusicSongId` | The song's current Apple Music number. Written only when the song is known. |
| `MeedyaMeta:AppleMusicFormerSongIds` | The numbers the song had before, kept and added to on each download, never removed. Appears when Apple Music sends an earlier number for the song, or when the song's number changes (the old number then moves here). |
| `MeedyaMeta:SpatialAudioCodec` | The spatial format (Dolby Atmos, Dolby Digital or binaural), worked out from the audio file |
| `MeedyaMeta:SpatialType`, `MeedyaMeta:isBinaural`, `MeedyaMeta:isDownmix` | The same quality marks as in the `com.apple.iTunes` group: written to both groups. `isBinaural` is set to Y on a binaural AAC or AAC-HE track: a stereo mix made to sound as if it comes from around you when played on headphones. Other tracks have it removed. |
| `MeedyaMeta:SongLinkSpotifyUrl`, `MeedyaMeta:SongLinkTidalUrl`, `MeedyaMeta:SongLinkYouTubeMusicUrl` and so on | Where the album can be found on another music service, as reported by song.link: one tag named `SongLink…Url` for each service that has a match. Written only when you turn on the song.link links option in **Settings > Metadata** and have an access key. |
| `MeedyaMeta:SubtitlesSrtLanguage`, `MeedyaMeta:SubtitlesSrtPurpose`, `MeedyaMeta:SubtitlesVttLanguage`, `MeedyaMeta:SubtitlesVttPurpose` | The language and purpose of embedded subtitle text. Only when subtitle embedding is turned on. |

</details>

<details>
<summary>More detail: tags that only exist under iTunes</summary>

A few tags are written only under `com.apple.iTunes`, with no MeedyaMeta copy:

| Atom | What it records |
|---|---|
| `com.apple.iTunes:isLossless` | `Y` on lossless (ALAC) files |
| `com.apple.iTunes:EncodeSource` | "Web", for a song matched with the Apple Music catalogue |
| `com.apple.iTunes:iTunesMediaType` | "Music", for a song matched with the Apple Music catalogue |
| `com.apple.iTunes:isMedley` | `Y`, only when the title contains "Medley" and the song is matched |
| `com.apple.iTunes:subtitles-srt`, `com.apple.iTunes:subtitles-vtt` | The subtitle text. Only when subtitle embedding is turned on. |
| `com.apple.iTunes:ChannelConfig` | The speaker layout, for example `5.1.4` or `7.1` |
| `com.apple.iTunes:replaygain_track_gain`, `com.apple.iTunes:replaygain_track_peak`, `com.apple.iTunes:replaygain_album_gain`, `com.apple.iTunes:replaygain_album_peak` | Loudness values. Only when ReplayGain is turned on. |
| `com.apple.iTunes:replaygain_reference_loudness` | The loudness the values above are steered towards (your **Reference Level** setting) |
| `com.apple.iTunes:Acoustid Fingerprint`, `com.apple.iTunes:Acoustid Id` | A sound fingerprint and the matching AcoustID recording ID. Only when AcoustID is turned on. |
| `com.apple.iTunes:MusicBrainz Track Id` | The MusicBrainz number of the recording. Only when AcoustID is turned on, names exactly one recording, and the file has no number already. |

</details>

---

## Older names

Earlier versions of MeedyaDL wrote some details under other names. When MeedyaDL changes a file anyway, it moves the older names in that file to the new ones, and removes an older name only once the new one holds the same value. MeedyaDL never opens a file just to rename its tags, so files you downloaded earlier keep the older names until something else changes them.

An older name stays where it is when the new name already holds something different, when the older name could mean more than one thing and not every meaning is recorded, or, in the `com.apple.iTunes` group, when nothing in the file shows that a MeedyaSuite app wrote it.

<details>
<summary>More detail: older names and what replaced them</summary>

| Older name | Now written as |
|---|---|
| `MeedyaMeta:AlbumArtistName` | `AppleMusicAlbumArtistName` (MeedyaMeta) |
| `MeedyaMeta:AlbumContentRating` | `AppleMusicAlbumContentRating` (MeedyaMeta) |
| `MeedyaMeta:AlbumGenre` | `AppleMusicAlbumGenre` (MeedyaMeta) |
| `MeedyaMeta:AlbumReleaseDate` | `AppleMusicAlbumReleaseDate` (MeedyaMeta) |
| `MeedyaMeta:AmazonMusicUrl` | `SongLinkAmazonMusicUrl` (MeedyaMeta) |
| `MeedyaMeta:AmazonStoreUrl` | `SongLinkAmazonStoreUrl` (MeedyaMeta) |
| `MeedyaMeta:AnghamiUrl` | `SongLinkAnghamiUrl` (MeedyaMeta) |
| `MeedyaMeta:AppleAlbumContentRating` | `AppleMusicAlbumContentRating` (MeedyaMeta) |
| `MeedyaMeta:AppleAlbumReleaseDate` | `AppleMusicAlbumReleaseDate` (MeedyaMeta) |
| `MeedyaMeta:AppleArtistID` | `AppleMusicAlbumArtistId` (MeedyaMeta), `AppleMusicArtistId` (MeedyaMeta) |
| `MeedyaMeta:AppleAudioTraits` | `AppleMusicAudioTraits` (MeedyaMeta) |
| `MeedyaMeta:AppleComposerName` | `AppleMusicComposerName` (MeedyaMeta) |
| `MeedyaMeta:AppleCopyright` | `AppleMusicCopyright` (MeedyaMeta) |
| `MeedyaMeta:AppleDigitalMaster` | `AppleMusicDigitalMaster` (MeedyaMeta) |
| `MeedyaMeta:AppleDurationMs` | `AppleMusicDurationMs` (MeedyaMeta) |
| `MeedyaMeta:AppleEditorialNote` | `AppleMusicEditorialNote` (MeedyaMeta) |
| `MeedyaMeta:AppleGenres` | `AppleMusicGenres` (MeedyaMeta) |
| `MeedyaMeta:AppleHasLyrics` | `AppleMusicHasLyrics` (MeedyaMeta) |
| `MeedyaMeta:AppleIsCompilation` | `AppleMusicIsCompilation` (MeedyaMeta) |
| `MeedyaMeta:AppleIsComplete` | `AppleMusicIsComplete` (MeedyaMeta) |
| `MeedyaMeta:AppleIsSingle` | `AppleMusicIsSingle` (MeedyaMeta) |
| `MeedyaMeta:AppleLastModified` | Removed when it holds a list of numbers where a date belongs; that value is not carried over. |
| `MeedyaMeta:AppleLastModifiedDate` | `LastModified` (MeedyaMeta) |
| `MeedyaMeta:AppleMasteredForItunes` | `AppleMusicMasteredForItunes` (MeedyaMeta) |
| `MeedyaMeta:AppleMusicURL` | `AppleMusicTrackUrl` (MeedyaMeta) |
| `MeedyaMeta:AppleMusicUrl` | `SongLinkAppleMusicUrl` (MeedyaMeta) |
| `MeedyaMeta:ApplePlayParamsId` | `AppleMusicPlayParamsId` (MeedyaMeta) |
| `MeedyaMeta:ApplePreviewUrl` | `AppleMusicPreviewUrl` (MeedyaMeta) |
| `MeedyaMeta:AppleRecordLabel` | `AppleMusicRecordLabel` (MeedyaMeta) |
| `MeedyaMeta:AppleReleaseDate` | `AppleMusicReleaseDate` (MeedyaMeta) |
| `MeedyaMeta:AppleSongID` | `AppleMusicSongId` (MeedyaMeta) |
| `MeedyaMeta:AppleTrackCount` | `AppleMusicTrackCount` (MeedyaMeta) |
| `MeedyaMeta:AppleTrackUrl` | `AppleMusicTrackUrl` (MeedyaMeta) |
| `MeedyaMeta:AppleUPC` | `AppleMusicUPC` (MeedyaMeta) |
| `MeedyaMeta:AudioTraits` | `AppleMusicAudioTraits` (MeedyaMeta) |
| `MeedyaMeta:AudiomackUrl` | `SongLinkAudiomackUrl` (MeedyaMeta) |
| `MeedyaMeta:AudiusUrl` | `SongLinkAudiusUrl` (MeedyaMeta) |
| `MeedyaMeta:BandcampUrl` | `SongLinkBandcampUrl` (MeedyaMeta) |
| `MeedyaMeta:BoomplayUrl` | `SongLinkBoomplayUrl` (MeedyaMeta) |
| `MeedyaMeta:Composer` | `AppleMusicComposerName` (MeedyaMeta) |
| `MeedyaMeta:ContentRating` | `AppleMusicContentRating` (MeedyaMeta) |
| `MeedyaMeta:Copyright` | `AppleMusicCopyright` (MeedyaMeta) |
| `MeedyaMeta:DeezerUrl` | `SongLinkDeezerUrl` (MeedyaMeta) |
| `MeedyaMeta:DurationMs` | `AppleMusicDurationMs` (MeedyaMeta) |
| `MeedyaMeta:EditorialNotes` | Left in place; never moved. |
| `MeedyaMeta:Genres` | `AppleMusicGenres` (MeedyaMeta) |
| `MeedyaMeta:GoogleStoreUrl` | `SongLinkGoogleStoreUrl` (MeedyaMeta) |
| `MeedyaMeta:GoogleUrl` | `SongLinkGoogleUrl` (MeedyaMeta) |
| `MeedyaMeta:HasLyrics` | `AppleMusicHasLyrics` (MeedyaMeta) |
| `MeedyaMeta:ISRC` | `ISRC` (com.apple.iTunes) |
| `MeedyaMeta:IsAppleDigitalMaster` | `AppleMusicMasteredForItunes` (MeedyaMeta), `AppleMusicDigitalMaster` (MeedyaMeta) |
| `MeedyaMeta:IsCompilation` | `AppleMusicIsCompilation` (MeedyaMeta) |
| `MeedyaMeta:IsComplete` | `AppleMusicIsComplete` (MeedyaMeta) |
| `MeedyaMeta:IsSingle` | `AppleMusicIsSingle` (MeedyaMeta) |
| `MeedyaMeta:ItunesUrl` | `SongLinkiTunesUrl` (MeedyaMeta) |
| `MeedyaMeta:MotionArtPortraitURL` | `AppleMusicMotionArtPortraitURL` (MeedyaMeta) |
| `MeedyaMeta:MotionArtURL` | `AppleMusicMotionArtURL` (MeedyaMeta) |
| `MeedyaMeta:MotionArtworkSquareURL` | `MotionArtURL` (com.apple.iTunes), `AppleMusicMotionArtURL` (MeedyaMeta) |
| `MeedyaMeta:MotionArtworkTallURL` | `MotionArtPortraitURL` (com.apple.iTunes), `AppleMusicMotionArtPortraitURL` (MeedyaMeta) |
| `MeedyaMeta:NapsterUrl` | `SongLinkNapsterUrl` (MeedyaMeta) |
| `MeedyaMeta:PandoraUrl` | `SongLinkPandoraUrl` (MeedyaMeta) |
| `MeedyaMeta:PlayParamsID` | `AppleMusicPlayParamsId` (MeedyaMeta) |
| `MeedyaMeta:PreviewURL` | `AppleMusicPreviewUrl` (MeedyaMeta) |
| `MeedyaMeta:RecordLabel` | `AppleMusicRecordLabel` (MeedyaMeta) |
| `MeedyaMeta:SoundcloudUrl` | `SongLinkSoundcloudUrl` (MeedyaMeta) |
| `MeedyaMeta:SpinrillaUrl` | `SongLinkSpinrillaUrl` (MeedyaMeta) |
| `MeedyaMeta:SpotifyUrl` | `SongLinkSpotifyUrl` (MeedyaMeta) |
| `MeedyaMeta:TidalUrl` | `SongLinkTidalUrl` (MeedyaMeta) |
| `MeedyaMeta:TrackCount` | `AppleMusicTrackCount` (MeedyaMeta) |
| `MeedyaMeta:TrackReleaseDate` | `AppleMusicReleaseDate` (MeedyaMeta) |
| `MeedyaMeta:YandexUrl` | `SongLinkYandexUrl` (MeedyaMeta) |
| `MeedyaMeta:YoutubeMusicUrl` | `SongLinkYouTubeMusicUrl` (MeedyaMeta) |
| `MeedyaMeta:YoutubeUrl` | `SongLinkYouTubeUrl` (MeedyaMeta) |
| `com.apple.iTunes:AlbumArtistSort` | Left in place; never moved. |
| `com.apple.iTunes:ArtistID` | `AlbumArtistID` (com.apple.iTunes), `iTunesArtistID` (com.apple.iTunes) |
| `com.apple.iTunes:ArtistName` | `AppleMusicAlbumArtistName` (MeedyaMeta) |
| `com.apple.iTunes:Barcode` | `BARCODE` (com.apple.iTunes) |
| `com.apple.iTunes:CatalogID` | `iTunesCatalogID` (com.apple.iTunes), `StoreID/AppleMusic` (com.apple.iTunes) |
| `com.apple.iTunes:Copyright` | `COPYRIGHT` (com.apple.iTunes) |
| `com.apple.iTunes:EditorialNotes` | Left in place; never moved. |
| `com.apple.iTunes:IsAppleDigitalMaster` | `AlbumMasteredForItunes` (com.apple.iTunes), `AppleDigitalMaster` (com.apple.iTunes) |
| `com.apple.iTunes:IsCompilation` | `COMPILATION` (com.apple.iTunes) |
| `com.apple.iTunes:IsComplete` | `AlbumIsComplete` (com.apple.iTunes) |
| `com.apple.iTunes:IsSingle` | `AlbumIsSingle` (com.apple.iTunes) |
| `com.apple.iTunes:Label` | `LABEL` (com.apple.iTunes) |
| `com.apple.iTunes:TrackCount` | `AlbumTrackCount` (com.apple.iTunes), `TOTALTRACKS` (com.apple.iTunes) |

</details>

---

## Per-format support

MeedyaDL downloads are M4A (music) and M4V or MP4 (music videos). The table shows how well each tag type is supported if your files are converted to another format. MeedyaDL leaves a FLAC file with no spare room for tags untouched rather than risk damaging it.

<details>
<summary>More detail: support by file format</summary>

| Kind of tag | M4A / M4V | FLAC | MP3 | OGG / Opus |
|---|---|---|---|---|
| Standard tags (title, artist, album and so on) | Yes | Yes | Yes | Yes |
| Cover artwork | Yes | Yes | Yes | Yes |
| iTunes freeform tags | Yes | Partly | Partly | Partly |
| MeedyaMeta tags | Yes | Yes | Yes | Yes |
| ReplayGain | Yes | Yes | Yes | Yes |
| BPM | Not written yet | Not written by MeedyaDL | Not written by MeedyaDL | Not written by MeedyaDL |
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
