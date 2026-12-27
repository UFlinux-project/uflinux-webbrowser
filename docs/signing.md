# Browser release signatures

The build workflow produces test APKs with disposable keys. These cannot be
published to the UFLinux feed. Release packages need native APKv3 signatures
and detached SHA-384 signatures over the published files. The apps importer
verifies both against `keys/uflinux-2026.ec384.pub`.

Use a verified copy of the Zstandard-enabled UFLinux apk-tools and check the
public key fingerprint independently. From the project root, with the downloaded
package and signature in the current directory, run the following for each file.

```sh
apk --keys-dir "$PWD/keys" verify "$file"
openssl dgst -sha384 -verify keys/uflinux-2026.ec384.pub -signature "$file.sig" "$file"
```
