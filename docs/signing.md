# Browser release signatures

The build uses disposable abuild keys. The collection job audits the local
packages and assembles native APKv3 assets compressed with Zstandard level 9.
The protected `apk-signing` job checks that its P-384 private key matches
`keys/uflinux-2026.ec384.pub`. It signs the APKs and then signs their exact
published bytes separately with SHA-384. The apps project verifies both
signatures before adding the browser to the shared feed.

Use a verified copy of the Zstandard-enabled UFLinux apk-tools and check the
public key fingerprint independently. From the project root, with the downloaded
package and signature in the current directory, run the following for each file.

```sh
apk --keys-dir "$PWD/keys" verify "$file"
openssl dgst -sha384 -verify keys/uflinux-2026.ec384.pub -signature "$file.sig" "$file"
```
