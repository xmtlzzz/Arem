# Arem update verification key

The public key in `update-p256.pub` uses the Windows CNG EccPublicBlob format for ECDSA P-256. Its SHA-256 fingerprint is `ee7f685a7f981c0a541b96228986f9476032e1f92841fb925a520aebaee6d774`.

`update-test.sig` is a 64-byte IEEE P1363 test signature. To check a verifier, hash the following ASCII line with SHA-256, excluding the newline. The first field is the lowercase SHA-256 digest of the three bytes `abc`. Two spaces separate the digest and the exact filename.

```text
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  Arem-signature-test.bin
```

The signature covers this test vector only. Publishing the key does not sign any previous release or enable signature checks in existing clients.
