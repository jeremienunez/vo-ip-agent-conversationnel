# Scripts

| Script | Rôle |
|--------|------|
| `bootstrap.sh` | Installe la version de Rust du projet, `cargo-llvm-cov` et `cargo-deny` |
| `dev-certificate.sh` | Crée un certificat de développement pour SIP sur TLS |
| `smoke-test.sh` | Vérifie qu'une plateforme démarrée répond, de l'API à la base |
| `release-notes.sh` | Extrait de `CHANGELOG.md` les notes d'une version, et vérifie son numéro |

Les commandes courantes sont dans le `Makefile` : `make help`.
