# Configuration

| Dossier | Contenu |
|---------|---------|
| `environments/` | Modèle de fichier `.env`. Copier `dev.env.template` en `.env` à la racine et y renseigner les secrets |
| `tls/` | Certificat du serveur SIP, ignoré par Git |
| `prometheus/` | Collecte des métriques et règles d'alerte |
| `grafana/` | Sources de données et tableaux de bord |
| `loki/`, `tempo/` | Stockage des journaux et des traces pour le développement |

- Aucun secret n'est versionné.
- Chaque variable est décrite dans [`docs/architecture/deployment.md`](../docs/architecture/deployment.md).
