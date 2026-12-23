# Publier une version

1. Choisir le numéro ([versionnage sémantique](https://semver.org/lang/fr/)) et l'écrire dans `Cargo.toml`, section `[workspace.package]`, et dans `docs/api/openapi.yaml`, puis lancer `cargo build` pour mettre `Cargo.lock` à jour.
2. Dans `CHANGELOG.md`, ranger le contenu de `[Unreleased]` sous `## [X.Y.Z] - AAAA-MM-JJ`, et ajouter la version au résumé en fin de fichier.
3. Vérifier : `./scripts/release-notes.sh vX.Y.Z` affiche les notes.
4. Une fois ces changements sur `main` :

```bash
git tag vX.Y.Z
git push origin vX.Y.Z
```

`release.yml` relance alors toutes les vérifications, construit l'image, la publie sur `ghcr.io` avec les étiquettes `X.Y.Z` et `X.Y`, puis crée la version sur GitHub. Rien n'est publié si une vérification échoue.

À la première publication, l'image est privée : GitHub permet de la rendre publique dans les réglages du paquet.
