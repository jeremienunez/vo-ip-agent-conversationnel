# Configuration

- `environments/` : modèles de fichiers `.env`. Copier `dev.env.template` en `.env` à la racine et renseigner les secrets localement.
- `prometheus/` : collecte et règles d'alerte.
- `grafana/` : sources de données et tableaux de bord.
- `loki/`, `tempo/` : stockage des journaux et des traces pour le développement.
- `docker/` : réservé aux variantes de Docker Compose. Le fichier principal est `docker-compose.yml`, à la racine.

## Bonnes pratiques
- Ne versionnez jamais les secrets effectifs. Utilisez des fichiers suffixés `.template`.
- Documentez chaque variable dans un tableau (nom, description, défaut) dans `docs/architecture/deployment.md`.
- Synchronisez la configuration avec Vault/Secrets Manager.
