# Certificat du serveur SIP

`docker-compose.yml` lit ici `certificate.pem` et `key.pem`. Git ignore ces deux fichiers.

`./scripts/dev-certificate.sh voip.local 192.168.1.10` en crée un pour le développement. En production, utiliser un certificat reconnu par les téléphones.
