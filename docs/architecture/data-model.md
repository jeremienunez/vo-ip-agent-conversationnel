# Modèle de données

## 1. Schéma en place

Les migrations sont dans `crates/common/migrations/` et sont appliquées par les services au démarrage (`sqlx`). Ne jamais modifier une migration publiée : en ajouter une.

```mermaid
erDiagram
    USERS ||--o{ DEVICES : owns
```

- `users(id, email, display_name, role, status, created_at, updated_at)` : agents et administrateurs. L'adresse est unique sans tenir compte de la casse.
- `devices(id, user_id, auth_username, realm, auth_ha1, type, status, created_at, updated_at)` : terminaux SIP. L'adresse SIP est `sip:<auth_username>@<realm>`.
- `call_sessions(id, sip_call_id, node, caller, callee, direction, transferred_to, codec, started_at, answered_at, ended_at, outcome, sip_status, end_reason, packet_loss_percent, jitter_ms, mos)` : journal des appels. `caller` et `callee` sont des adresses SIP, pas des clés étrangères : le journal survit à la suppression des comptes. `transferred_to` est la personne qui a pris la place de l'une des deux, après un transfert.

`auth_ha1` est l'empreinte `MD5(utilisateur:realm:motdepasse)` imposée par l'authentification SIP Digest. Le mot de passe n'est pas conservé, mais cette empreinte suffit pour s'authentifier sur le domaine : elle se protège comme un mot de passe.

`node` identifie l'instance de signalisation. À son redémarrage, elle ferme avec l'issue `interrupted` les appels qu'elle avait laissés ouverts.

## 2. En mémoire seulement

Les téléphones enregistrés et les appels en cours sont dans la mémoire du service de signalisation. Ils disparaissent à son arrêt.

## 3. À décider

- Durée de conservation du journal : rien n'est effacé aujourd'hui. Le cahier des charges évoque 12 mois.
- Chiffrement au repos de `auth_ha1`.
- Tables des trunks et du routage, le jour où ils existeront.
