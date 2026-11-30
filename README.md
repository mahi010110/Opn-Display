# Opn-Display

Une application de bureau pour apprendre à administrer une infrastructure.
Les machines du lab tournent sur le PC, chacune avec son terminal dans
l'app. À côté, une IA construit le lab, y pose des pannes, explique, et
vérifie les réparations avec des tests qu'elle lance.

C'est le projet fil rouge du titre professionnel Administrateur
d'infrastructures sécurisées (AIS), présenté à l'examen en juillet 2027.

![Le lab ouvert dans l'app : le schéma, le terminal de sw2 et le panneau de l'IA](docs/captures/lab-stp.png)

*L'app lancée pour de vrai, sur un vrai lab : deux switchs reliés deux
fois. STP bloque swp26 sur sw2 (le voyant ambre), et le terminal de sw2 le
confirme.*

## Ce que fait l'app

- On décrit un lab en une phrase. L'IA le propose en schéma, l'app le
  vérifie comme un vrai réseau, puis on le lance.
- Chaque machine est un conteneur Debian : postes, serveurs, routeurs, et
  switchs Linux avec VLAN 802.1Q, trunks et STP. Les câbles sont des paires
  veth, les réglages réseau ceux de systemd-networkd.
- Chaque machine a son terminal dans l'app. Un clic sur un switch ouvre sa
  fiche : ses ports, la machine en face, leur VLAN et leur état STP.
- L'IA lit l'état du lab et lance des commandes dans les machines, avec
  l'accord de l'utilisateur. Elle pose des pannes, tirées d'un catalogue ou
  inventées, et vérifie la réparation avec les tests écrits au moment de la
  pose.
- Elle se règle : trois niveaux (Prof, Coach, Silencieuse), un réglage par
  comportement, ou une IA qui change de niveau selon les résultats. Sa
  mémoire et son journal se lisent et se corrigent.
- Elle se branche par une clé API (OpenAI, Anthropic, Mistral, OpenRouter),
  par un modèle local avec Ollama, ou par l'abonnement ChatGPT avec Codex.

## STP pour de vrai

On débranche swp25 depuis le terminal de sw2 (`ip link set swp25 down`). Le
lien passe en pointillé et ses voyants s'éteignent. swp26 passe en écoute,
puis en apprentissage, puis transmet : le trafic reprend par l'autre lien.

<p>
  <img src="docs/captures/stp-debranche.png" width="49%" alt="Juste après le débranchement : swp26 en écoute">
  <img src="docs/captures/stp-bascule.png" width="49%" alt="Huit secondes plus tard : swp26 transmet">
</p>

*À gauche, juste après le débranchement : le lien du haut n'a plus de
lien, swp26 écoute. À droite, huit secondes plus tard : swp26 transmet.*

Coupure mesurée : 8,5 secondes, deux fois le retard de STP. L'app règle les
minuteries au plus court que permet la norme 802.1D (hello 2 s, âge maximal
6 s, retard 4 s). Avec les valeurs par défaut, la coupure durerait 30
secondes. Le détail est dans [docs/mesures.md](docs/mesures.md), partie 17.

## D'autres écrans

Ces captures utilisent des données d'exemple.

![Nouveau lab : l'IA propose deux VLAN sur deux switchs, et un routeur relié par un trunk](docs/captures/nouveau-lab-vlan.png)

*Nouveau lab. L'IA propose deux VLAN sur deux switchs reliés deux fois, et
un routeur relié par un trunk, une sous-interface par VLAN.*

![La fiche d'un switch : chaque port, son type, la machine en face, son mode, ses VLAN et son état STP](docs/captures/fiche-switch-vlan.png)

*La fiche d'un switch. Elle montre et ne règle pas : on règle dans le
terminal du switch, comme sur un vrai.*

![Une panne posée dans le premier lab, avec sa carte en haut du panneau de l'IA](docs/captures/panne.png)

*Une panne posée. Sa carte reste en haut du panneau de l'IA, avec un indice
et « C'est réparé », qui lance les tests.*

![Régler l'IA : par niveau, un réglage par comportement, ou une IA qui s'adapte](docs/captures/regler-ia.png)

![Le lab des VLAN dans le thème sombre](docs/captures/lab-vlan-sombre.png)

## Où en est le projet

L'app se construit par étapes. Chaque étape marche et peut se montrer.

1. Les maquettes des écrans, avec le matériel d'OpenContact. Fait.
2. L'app vérifie le PC (Windows 11, WSL2, virtualisation, mémoire) et
   installe son Linux : Debian dans WSL2, puis Incus. Fait, et essayé sur
   un PC Windows 11.
3. Un premier lab Linux, ses câbles et ses terminaux. Fait, et essayé sur
   le même PC.
4. L'IA : le branchement, ses outils dans le lab avec l'accord, les pannes
   et leur vérification, le lab construit par l'IA, ses réglages, sa
   mémoire et son journal. Fait.
5. Le réseau. Les switchs, les VLAN, les trunks, le routage entre VLAN et
   STP sont faits. Restent RSTP, l'agrégation de liens (LACP), VRRP, le
   NAT, la capture et la dégradation d'un câble, et la vue des baies.
6. Les services et la haute disponibilité : DNS, DHCP, web, bases de
   données, équilibrage de charge, supervision, sauvegarde.
7. Les machines virtuelles : Windows Server et Active Directory, et les
   images d'autres constructeurs que l'utilisateur fournit.
8. Les pare-feu et la sécurité : OPNsense, VPN, Wazuh, Suricata, Kali.
9. Le stockage et le WiFi simulé.
10. ESXi.
11. macOS, l'installeur et la version publique.
12. Le pilotage de Packet Tracer, de Cisco Modeling Labs et de VMware, pour
    ce qui ne peut pas s'émuler, comme les images Cisco.

Les VLAN sont écrits et passent les tests du moteur, mais ne sont pas
encore essayés pour de vrai : le noyau de l'environnement de développement
ne filtre pas les VLAN dans un pont. L'app le vérifie avant de lancer un
lab, et le dit. Celui de WSL2 sait le faire.

## La technique

- Rust pour le moteur : Incus, les câbles, les réglages de
  systemd-networkd, la vérification des labs, les pannes et l'IA. L'app de
  bureau est en Tauri 2.
- React 19 et TypeScript pour les écrans, xterm.js pour les terminaux.
- Incus pour les machines du lab : dans un Debian sous WSL2 sur Windows, ou
  l'Incus du système sous Linux.
- Le réseau du lab avec ce que fournit le noyau Linux : paires veth, ponts
  qui filtrent les VLAN, STP 802.1D, sous-interfaces 802.1Q.
- L'IA est une boucle d'agent écrite à la main en Rust, sans framework :
  formats d'OpenAI et d'Anthropic, Ollama en local, Codex par un relais
  MCP. L'accord de l'utilisateur est appliqué par l'app, pas par la
  consigne de l'IA, qu'un texte piégé pourrait détourner.
- Le matériel d'interface « Utilitaire 98 » (jetons, polices, icônes
  pixelarticons), repris d'OpenContact, un autre projet du même auteur.
- 110 tests pour le moteur, clippy sans avertissement pour Linux et pour
  Windows, et un installeur Windows fabriqué par GitHub Actions à chaque
  envoi.

## Comment le projet avance

- Fidèle à la réalité : ce que l'app émule se fait comme en vrai. Les
  switchs sont de vrais switchs Linux, réglés avec `ip` et `bridge`, et
  l'IA donne l'équivalent Cisco. Quand un choix s'éloigne de ce qui se fait
  en vrai, c'est dit.
- Ce qui peut se mesurer se mesure avant d'être décidé
  ([docs/mesures.md](docs/mesures.md)) : le noyau de WSL2, la mémoire d'un
  conteneur, STP.
- Chaque écran passe par une maquette validée
  ([maquettes/](maquettes/README.md)), et chaque décision est datée dans
  [docs/carnet.md](docs/carnet.md).
- Le code est écrit avec Claude Code, l'agent de programmation
  d'Anthropic. Le produit, les choix et la validation de chaque écran
  restent à l'auteur, qui essaie chaque étape sur son PC.

## Lancer le projet

Il faut Rust, Node 22, et sous Linux un Incus. Sous Linux, l'app doit
tourner en root pour poser les câbles, pour l'instant. Sous Windows, elle
installe elle-même Debian dans WSL2 et Incus.

```sh
cd app
npm ci
npm run tauri dev
```

L'installeur Windows se télécharge dans l'onglet Actions du dépôt
(`opn-display-windows`). Le code est rangé comme le dit
[app/README.md](app/README.md).

## Les documents

- [docs/projet.md](docs/projet.md) : le produit, et ce qui est décidé.
- [docs/architecture.md](docs/architecture.md) : comment c'est construit,
  et ce qui est codé.
- [docs/mesures.md](docs/mesures.md) : les mesures, avec leur date et leur
  source.
- [docs/carnet.md](docs/carnet.md) : les décisions, datées.
- [docs/questions-ouvertes.md](docs/questions-ouvertes.md) : ce qui reste
  à trancher.

## Le nom et la licence

Opn-Display est un nom de travail. Le projet sera libre et gratuit ; sa
licence n'est pas encore choisie.
