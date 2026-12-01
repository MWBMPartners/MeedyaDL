# Terms of Service

**Last updated: 2026-12-01**

By downloading, installing, or using MeedyaDL ("the Software"), you agree to the following terms.

## 1. Licence

MeedyaDL is open-source software licensed under the MIT Licence. See [LICENSE](LICENSE) for the full text.

The one exception is the MeedyaDL name, logo, wordmark, and icons. Those are not open source — they are copyright MeedyaSuite, all rights reserved, and may not be reused outside MeedyaDL without written permission. See [assets/brand/LICENSE](assets/brand/LICENSE) for the full text of that separate notice.

## 2. Disclaimer of Warranty

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR DEALINGS IN THE SOFTWARE.

## 3. No Affiliation

MeedyaDL is **not affiliated with, endorsed by, or sponsored by Apple Inc., Spotify, Google (YouTube), or the BBC**. Apple Music, Spotify, YouTube, YouTube Music, and BBC iPlayer are trademarks of their respective owners.

MeedyaDL uses official APIs with user-provided authentication credentials. The developers do not provide, distribute, or host any copyrighted content.

## 4. User Responsibility

You are solely responsible for:

- Ensuring your use of MeedyaDL complies with applicable local laws and regulations
- Ensuring your use complies with the terms of service of any media platform you access through MeedyaDL
- Safeguarding your own authentication credentials (cookies, API keys, tokens)
- Any content you download using the Software

## 5. Data Collection

MeedyaDL does **not** collect personal data by default. The main things to know about what the app reads and what it contacts are:

- **Crash reporting**: off unless you switch it on. Sends anonymous crash data to help fix bugs. No personal data, download history, or music library information is collected. Toggle in Settings > Advanced.
- **Clipboard monitoring**: when enabled, checks clipboard text for URL patterns only. Clipboard contents are never stored or transmitted.
- **Update and feature-availability checks**: from time to time the app checks whether a newer version of MeedyaDL is available (on GitHub, where releases are published) and asks our servers whether any feature has been temporarily switched off. The update check identifies the app and its version. The availability check sends the app version, the operating system and its version, and the processor type. **No install identifier, account, locale or settings data is sent** with either. As with any internet request, the receiving service can see your internet address. If a check fails (for example, you are offline), the app simply continues with its last known state.
- **Setting up and updating**: during setup, and when you install or update a part, the app downloads Python, GAMDL and the helper tools from where they are published (GitHub, the Python Package Index, our tools mirror, the tool makers' own download sites, or a package manager such as Homebrew or apt). If FFmpeg is missing when the app needs it to check your downloaded files, the app installs it by itself. Those services receive an ordinary download request, including your internet address.
- **Connection check before downloads**: to tell whether you are online, the app contacts Cloudflare (and Google if that does not answer), then the service you are downloading from (Apple Music, or Spotify in the developer-only preview). Nothing about you, your account or your library is added to these checks.
- **Apple**: downloading, and adding details to your files, means asking Apple about the items you choose, using the sign-in details or developer keys you provide where they are needed. If a file you downloaded fails its check, the app may download that one song or video again by itself, including after you next start the app (you can switch this off).
- **Checks for newer versions of the download engine and helper tools**: when the app checks for updates, it also asks the public places where GAMDL and the helper tools it installed for you are published (their public release pages, and our own tools mirror) whether a newer version exists. These requests identify themselves either as MeedyaDL with its version number or as an ordinary web browser, and carry nothing about you, your account or your library.
- **Opt-in features that contact other companies**: a small number of features are switched off by default because turning them on means MeedyaDL asks another company's service to do the one specific job you asked for. Each one sends only what that job needs — never your name, your Apple Music account, or anything about your library beyond the one item being looked up:
  - **song.link (run by a company called Odesli)**: if you turn on "Links on Other Music Services", MeedyaDL sends the downloaded album's own Apple Music link, so song.link can tell you where else that album is available.
  - **Deezer**: if you turn on the cover-art upgrade feature, MeedyaDL sends the album's release barcode, so Deezer can offer a bigger cover picture if it has one.
  - **MusicBrainz**: if you turn on MusicBrainz video lookup or music video companion downloads, MeedyaDL sends track identifiers (such as an ISRC) so MusicBrainz can look up related videos and links. If those find nothing, and the search fallback is on (it is on by default once either feature is on), MeedyaDL also sends the **artist name and song title**, and the album's Apple Music number.
  - **AcoustID**: if you turn on audio fingerprinting, MeedyaDL sends an audio fingerprint generated from the track (not the audio file itself), so AcoustID can identify the recording.

  Every one of these features is off by default, and turning one on only affects requests for that feature — it never adds anything to any of the other checks described on this page.

See [SECURITY.md](SECURITY.md) for a full list of security measures and data handling practices.

## 6. Third-Party Dependencies

MeedyaDL depends on third-party software (GAMDL, FFmpeg, Python, etc.) which have their own licences and terms. By using MeedyaDL, you also agree to the terms of these dependencies. See the "Open Source Acknowledgements" and "Third-Party Licences" sections under Help > About in the app for the complete list.

## 7. Limitation of Liability

To the maximum extent permitted by law, the authors and contributors of MeedyaDL shall not be liable for any direct, indirect, incidental, special, consequential, or exemplary damages arising from the use of or inability to use the Software.

## 8. Changes to These Terms

These terms may be updated from time to time. Continued use of the Software after changes constitutes acceptance of the revised terms. The "Last updated" date at the top of this document reflects the most recent revision.

## 9. Contact

For questions about these terms, please open an [issue on GitHub](https://github.com/MWBMPartners/MeedyaDL/issues) (issues are public) or contact the maintainers via the email listed on the GitHub organisation profile.
