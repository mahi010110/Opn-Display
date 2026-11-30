//! Un lab : ses machines, ses câbles, et ce qu'il faut pour le faire tourner
//! dans Incus.
//!
//! Chaque lab a son projet Incus. Un câble est une paire veth, posée par
//! l'app là où tournent les machines, dont chaque bout entre dans une
//! machine comme une carte réseau. Elle passe tout ce qu'un vrai câble
//! passe, et aucun pont ni pare-feu ne se met entre les deux.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::incus::{self, IMAGE, Instance, incus, incus_avec};
use crate::systeme;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Sorte {
    Poste,
    Serveur,
    Routeur,
    Switch,
    ParFeu,
    Stockage,
}

impl Sorte {
    /// Le mot de l'IA et de l'utilisateur.
    pub fn mot(self) -> &'static str {
        match self {
            Sorte::Poste => "poste",
            Sorte::Serveur => "serveur",
            Sorte::Routeur => "routeur",
            Sorte::Switch => "switch",
            Sorte::ParFeu => "pare-feu",
            Sorte::Stockage => "stockage",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Interface {
    pub nom: String,
    /// L'adresse posée au départ, avec son masque : « 10.0.1.10/24 ».
    pub adresse: Option<String>,
    pub passerelle: Option<String>,
    /// Sur un port de switch : son VLAN d'accès, ou son trunk. Rien : le
    /// VLAN 1, comme un switch neuf.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vlan: Option<VlanPort>,
    /// Sur un routeur relié à un trunk : une sous-interface par VLAN, comme
    /// eth0.10.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sous_interfaces: Vec<SurVlan>,
}

/// Le VLAN d'un port de switch. Un trunk porte ses VLAN avec leur étiquette
/// 802.1Q, et le VLAN 1 sans étiquette, comme le VLAN natif d'un switch
/// Cisco réglé par défaut.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum VlanPort {
    Acces { vlan: u16 },
    Trunk { vlans: Vec<u16> },
}

/// Le VLAN 1 : celui de tous les ports d'un switch neuf, et le VLAN natif
/// d'un trunk.
pub const VLAN_PAR_DEFAUT: u16 = 1;

impl VlanPort {
    /// Le VLAN des trames qui arrivent sans étiquette.
    pub fn sans_etiquette(vlan: Option<&VlanPort>) -> u16 {
        match vlan {
            Some(VlanPort::Acces { vlan }) => *vlan,
            Some(VlanPort::Trunk { .. }) | None => VLAN_PAR_DEFAUT,
        }
    }

    /// Les VLAN qui passent avec leur étiquette.
    pub fn etiquetes(vlan: Option<&VlanPort>) -> &[u16] {
        match vlan {
            Some(VlanPort::Trunk { vlans }) => vlans,
            Some(VlanPort::Acces { .. }) | None => &[],
        }
    }
}

/// Une adresse dans un VLAN : la sous-interface d'un routeur (eth0.10), ou
/// l'interface d'un switch de niveau 3 (vlan10).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SurVlan {
    pub vlan: u16,
    pub adresse: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passerelle: Option<String>,
}

impl SurVlan {
    /// Le nom de l'interface : eth0.10 sur un routeur, vlan10 sur un switch.
    pub fn nom(&self, parent: Option<&str>) -> String {
        match parent {
            Some(parent) => format!("{parent}.{}", self.vlan),
            None => format!("vlan{}", self.vlan),
        }
    }
}

/// Un VLAN du lab et son réseau, pour la légende du schéma.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VlanDuLab {
    pub id: u16,
    pub reseau: Option<String>,
}

/// Un switch de 24 ou 48 ports a en plus quatre ports SFP+, pour relier les
/// switchs et les routeurs, comme un vrai switch d'accès.
pub const PORTS_SFP: u16 = 4;
pub const MODELES_DE_SWITCH: [u16; 3] = [8, 24, 48];
pub const PORTS_PAR_DEFAUT: u16 = 24;

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum TypeDePort {
    /// RJ45, 1 Gb/s.
    Cuivre,
    /// Un module SFP+, 10 Gb/s, pour la fibre ou un câble DAC.
    Sfp,
}

/// Le nom d'un port de switch. Linux refuse la barre oblique de Gi1/0/1.
pub fn nom_de_port(numero: u16) -> String {
    format!("swp{numero}")
}

pub fn numero_de_port(nom: &str) -> Option<u16> {
    nom.strip_prefix("swp")?.parse().ok()
}

/// Une route posée au départ : vers `destination`, passer par `passerelle`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub destination: String,
    pub passerelle: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub nom: String,
    pub sorte: Sorte,
    /// La place sur le schéma, en pour cent de sa largeur et de sa hauteur.
    pub x: f64,
    pub y: f64,
    pub interfaces: Vec<Interface>,
    #[serde(default)]
    pub routes: Vec<Route>,
    /// Elle fait passer les paquets d'un réseau à l'autre.
    #[serde(default)]
    pub transfere: bool,
    /// La mémoire qu'elle prendra, en octets, pour la montrer avant le
    /// lancement.
    #[serde(default)]
    pub memoire_prevue: u64,
    /// Un switch : son nombre de ports en cuivre, 8, 24 ou 48.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<u16>,
    /// Un switch de niveau 3 : son interface dans chaque VLAN qu'il route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub svi: Vec<SurVlan>,
    /// La priorité STP d'un switch : la plus basse fait la racine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priorite_stp: Option<u16>,
}

impl Machine {
    pub fn ports_cuivre(&self) -> u16 {
        self.ports.unwrap_or(PORTS_PAR_DEFAUT)
    }

    pub fn ports_sfp(&self) -> u16 {
        if self.ports_cuivre() >= 24 { PORTS_SFP } else { 0 }
    }

    /// Le type d'un port de ce switch, ou rien s'il n'existe pas.
    pub fn type_de_port(&self, numero: u16) -> Option<TypeDePort> {
        let cuivre = self.ports_cuivre();
        match numero {
            0 => None,
            n if n <= cuivre => Some(TypeDePort::Cuivre),
            n if n <= cuivre + self.ports_sfp() => Some(TypeDePort::Sfp),
            _ => None,
        }
    }
}

/// Ce que prend un conteneur Debian du lab à vide : 13 Mo mesurés
/// (`docs/mesures.md`, partie 15), arrondis au-dessus.
pub const MEMOIRE_CONTENEUR: u64 = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bout {
    pub machine: String,
    pub interface: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Cable {
    pub de: Bout,
    pub vers: Bout,
    /// Le réseau que porte le câble, écrit sur le schéma.
    pub reseau: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Lab {
    pub id: String,
    pub nom: String,
    pub machines: Vec<Machine>,
    pub cables: Vec<Cable>,
    /// Il entre dans le nom des câbles, qui doit tenir en 15 caractères.
    pub numero: u8,
    /// Ses VLAN et leur réseau. Vide pour un lab sans VLAN.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vlans: Vec<VlanDuLab>,
}

impl Lab {
    /// Un lab avec des VLAN : ses switchs filtrent les VLAN. Sans VLAN, ils
    /// restent de simples ponts, qui tournent même sur un noyau sans 802.1Q.
    pub fn a_des_vlan(&self) -> bool {
        self.machines.iter().any(|m| {
            !m.svi.is_empty()
                || m.interfaces
                    .iter()
                    .any(|i| i.vlan.is_some() || !i.sous_interfaces.is_empty())
        })
    }
}

fn interface(nom: &str, adresse: &str, passerelle: Option<&str>) -> Interface {
    Interface {
        nom: nom.into(),
        adresse: Some(adresse.into()),
        passerelle: passerelle.map(str::to_string),
        ..Interface::default()
    }
}

fn bout(machine: &str, interface: &str) -> Bout {
    Bout {
        machine: machine.into(),
        interface: interface.into(),
    }
}

/// Le premier lab : deux postes, chacun dans son réseau, et un routeur entre
/// les deux. Les adresses sont posées : pc1 joint pc2 dès le départ.
pub fn premier_lab() -> Lab {
    Lab {
        id: "premier-lab".into(),
        nom: "Premier lab".into(),
        numero: 1,
        machines: vec![
            Machine {
                nom: "pc1".into(),
                sorte: Sorte::Poste,
                x: 16.0,
                y: 46.0,
                interfaces: vec![interface("eth0", "10.0.1.10/24", Some("10.0.1.1"))],
                routes: Vec::new(),
                transfere: false,
                memoire_prevue: MEMOIRE_CONTENEUR,
                ports: None,
                svi: Vec::new(),
                priorite_stp: None,
            },
            Machine {
                nom: "routeur".into(),
                sorte: Sorte::Routeur,
                x: 50.0,
                y: 46.0,
                interfaces: vec![
                    interface("eth0", "10.0.1.1/24", None),
                    interface("eth1", "10.0.2.1/24", None),
                ],
                routes: Vec::new(),
                transfere: true,
                memoire_prevue: MEMOIRE_CONTENEUR,
                ports: None,
                svi: Vec::new(),
                priorite_stp: None,
            },
            Machine {
                nom: "pc2".into(),
                sorte: Sorte::Poste,
                x: 84.0,
                y: 46.0,
                interfaces: vec![interface("eth0", "10.0.2.10/24", Some("10.0.2.1"))],
                routes: Vec::new(),
                transfere: false,
                memoire_prevue: MEMOIRE_CONTENEUR,
                ports: None,
                svi: Vec::new(),
                priorite_stp: None,
            },
        ],
        cables: vec![
            Cable {
                de: bout("pc1", "eth0"),
                vers: bout("routeur", "eth0"),
                reseau: Some("10.0.1.0/24".into()),
            },
            Cable {
                de: bout("routeur", "eth1"),
                vers: bout("pc2", "eth0"),
                reseau: Some("10.0.2.0/24".into()),
            },
        ],
        vlans: Vec::new(),
    }
}

/// Le projet Incus du lab.
pub fn projet(lab: &Lab) -> String {
    format!("{PREFIXE}{}", lab.id)
}

/// Le début du nom de tous les projets Incus de l'app.
pub const PREFIXE: &str = "opn-display-";

/// Les labs construits, un fichier JSON chacun dans `dossier`, du plus
/// ancien au plus récent. Un fichier illisible est laissé de côté.
pub fn labs_ranges(dossier: &Path) -> Vec<Lab> {
    let Ok(entrees) = fs::read_dir(dossier) else {
        return Vec::new();
    };
    let mut labs: Vec<Lab> = entrees
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .filter_map(|texte| serde_json::from_str(&texte).ok())
        .collect();
    labs.sort_by_key(|l| l.numero);
    labs
}

/// Range un lab construit dans `dossier`.
pub fn ranger(dossier: &Path, lab: &Lab) -> Result<(), String> {
    fs::create_dir_all(dossier).map_err(|e| format!("Le lab ne se range pas : {e}"))?;
    let texte = serde_json::to_string_pretty(lab).map_err(|e| e.to_string())?;
    fs::write(dossier.join(format!("{}.json", lab.id)), texte)
        .map_err(|e| format!("Le lab ne se range pas : {e}"))
}

/// Retire le fichier d'un lab construit.
pub fn oublier(dossier: &Path, lab: &Lab) {
    let _ = fs::remove_file(dossier.join(format!("{}.json", lab.id)));
}

/// Le plus petit numéro libre : le Premier lab a le 1, et le numéro entre
/// dans le nom des câbles.
pub fn numero_libre(labs: &[Lab]) -> Option<u8> {
    (2..=u8::MAX).find(|n| labs.iter().all(|l| l.numero != *n))
}

/// Donne au lab proposé son numéro et son identifiant.
pub fn baptiser(mut lab: Lab, numero: u8) -> Lab {
    lab.numero = numero;
    lab.id = format!("lab-{numero}");
    lab
}

/// Retire le lab de la machine : ses machines, son projet Incus et ses
/// câbles. Rien ne revient.
pub fn supprimer(lab: &Lab) -> Result<(), String> {
    let projet = projet(lab);
    if incus::projet_existe(&projet) {
        for instance in incus::instances(&projet)? {
            incus(&["delete", &instance.nom, "--force", "--project", &projet])
                .map_err(|e| format!("{} ne se retire pas : {e}", instance.nom))?;
        }
        let _ = incus(&[
            "profile",
            "device",
            "remove",
            "default",
            "root",
            "--project",
            &projet,
        ]);
        incus(&["project", "delete", &projet])
            .map_err(|e| format!("Le lab ne se retire pas : {e}"))?;
    }
    // Retirer un bout d'une paire veth retire aussi l'autre.
    let ici = interfaces_ici().unwrap_or_default();
    for rang in 0..lab.cables.len() {
        let paire = paire(lab, rang);
        if ici.contains(&paire.de) {
            let _ = systeme::lancer("ip", &["link", "del", &paire.de]);
        } else if ici.contains(&paire.vers) {
            let _ = systeme::lancer("ip", &["link", "del", &paire.vers]);
        }
    }
    Ok(())
}

/// Les deux bouts d'un câble, tels qu'ils s'appellent hors des machines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Paire {
    pub de: String,
    pub vers: String,
    pub mac_de: String,
    pub mac_vers: String,
}

/// Les adresses MAC sont fixes : elles restent les mêmes d'une session à
/// l'autre, comme sur une vraie carte.
pub(crate) fn paire(lab: &Lab, rang: usize) -> Paire {
    let cable = rang + 1;
    Paire {
        de: format!("od{}-c{cable}a", lab.numero),
        vers: format!("od{}-c{cable}b", lab.numero),
        mac_de: format!("02:4f:44:{:02x}:{cable:02x}:01", lab.numero),
        mac_vers: format!("02:4f:44:{:02x}:{cable:02x}:02", lab.numero),
    }
}

/// Le bout de câble branché sur cette interface, s'il y en a un.
pub(crate) fn bout_branche(lab: &Lab, machine: &str, interface: &str) -> Option<String> {
    lab.cables.iter().enumerate().find_map(|(rang, cable)| {
        let paire = paire(lab, rang);
        if cable.de.machine == machine && cable.de.interface == interface {
            Some(paire.de)
        } else if cable.vers.machine == machine && cable.vers.interface == interface {
            Some(paire.vers)
        } else {
            None
        }
    })
}

const ENTETE: &str = "# Posé par Opn-Display au départ du lab. Tu peux le changer.\n";

/// Le pont d'un switch : tous ses ports y entrent.
pub(crate) const PONT: &str = "br0";

/// Les minuteries de STP, au plus court que permet 802.1D :
/// 2 × (retard − 1) ≥ âge maximal ≥ 2 × (hello + 1). Par défaut, 2, 20 et
/// 15 s : un port attendrait 30 s avant de transmettre.
pub const STP_HELLO: u16 = 2;
pub const STP_AGE_MAX: u16 = 6;
pub const STP_RETARD: u16 = 4;
const _: () = assert!(2 * (STP_RETARD - 1) >= STP_AGE_MAX && STP_AGE_MAX >= 2 * (STP_HELLO + 1));

/// Un fichier de systemd-networkd, qui règle le réseau dans l'image Debian
/// d'Incus, et ce qu'il contient. Rien : le fichier part de l'image.
pub(crate) type FichierReseau = (String, Option<String>);

fn lien(nom: &str) -> String {
    format!("{ENTETE}[Match]\nName={nom}\n\n[Link]\nRequiredForOnline=no\n\n[Network]\n")
}

fn adresse(texte: &mut String, adresse: &str, passerelle: Option<&str>) {
    texte.push_str(&format!("ConfigureWithoutCarrier=yes\nAddress={adresse}\n"));
    if let Some(passerelle) = passerelle {
        texte.push_str(&format!("Gateway={passerelle}\n"));
    }
}

/// Les routes de la machine dont la passerelle est dans ce réseau.
fn routes(texte: &mut String, machine: &Machine, adresse: &str) {
    for route in &machine.routes {
        if crate::reseau::dans_le_reseau(&route.passerelle, adresse) {
            texte.push_str(&format!(
                "\n[Route]\nDestination={}\nGateway={}\n",
                route.destination, route.passerelle
            ));
        }
    }
}

fn interface_vlan(nom: &str, vlan: u16) -> String {
    format!("{ENTETE}[NetDev]\nName={nom}\nKind=vlan\n\n[VLAN]\nId={vlan}\n")
}

/// Une adresse dans un VLAN : la sous-interface d'un routeur, ou le svi
/// d'un switch.
fn dans_un_vlan(fichiers: &mut Vec<FichierReseau>, machine: &Machine, nom: &str, sur: &SurVlan) {
    fichiers.push((format!("{nom}.netdev"), Some(interface_vlan(nom, sur.vlan))));
    let mut texte = lien(nom);
    adresse(&mut texte, &sur.adresse, sur.passerelle.as_deref());
    routes(&mut texte, machine, &sur.adresse);
    fichiers.push((format!("{nom}.network"), Some(texte)));
}

/// Les VLAN d'un port de switch, comme `bridge vlan` les pose. Un trunk
/// garde le VLAN 1 sans étiquette, le VLAN natif de 802.1Q.
fn vlans_du_port(vlan: Option<&VlanPort>) -> String {
    let natif = VlanPort::sans_etiquette(vlan);
    let mut texte = format!("\n[BridgeVLAN]\nPVID={natif}\nEgressUntagged={natif}\n");
    for etiquete in VlanPort::etiquetes(vlan) {
        texte.push_str(&format!("VLAN={etiquete}\n"));
    }
    texte
}

fn reglages_du_switch(lab: &Lab, machine: &Machine) -> Vec<FichierReseau> {
    let vlans = lab.a_des_vlan();
    let mut fichiers = Vec::new();
    for port in &machine.interfaces {
        let mut texte = lien(&port.nom);
        texte.push_str(&format!("Bridge={PONT}\n"));
        if vlans {
            texte.push_str(&vlans_du_port(port.vlan.as_ref()));
        }
        fichiers.push((format!("{}.network", port.nom), Some(texte)));
    }

    let mut pont = format!(
        "{ENTETE}[NetDev]\nName={PONT}\nKind=bridge\n\n[Bridge]\nSTP=yes\n\
         HelloTimeSec={STP_HELLO}\nMaxAgeSec={STP_AGE_MAX}\nForwardDelaySec={STP_RETARD}\n"
    );
    if let Some(priorite) = machine.priorite_stp {
        pont.push_str(&format!("Priority={priorite}\n"));
    }
    if vlans {
        pont.push_str("VLANFiltering=yes\n");
    }
    fichiers.push((format!("{PONT}.netdev"), Some(pont)));

    let mut texte = lien(PONT);
    texte.push_str("ConfigureWithoutCarrier=yes\nLinkLocalAddressing=no\n");
    for svi in &machine.svi {
        texte.push_str(&format!("VLAN={}\n", svi.nom(None)));
    }
    // Le pont lui-même n'entend que les VLAN où le switch a une adresse.
    if !machine.svi.is_empty() {
        texte.push_str("\n[BridgeVLAN]\nPVID=no\n");
        for svi in &machine.svi {
            texte.push_str(&format!("VLAN={}\n", svi.vlan));
        }
    }
    fichiers.push((format!("{PONT}.network"), Some(texte)));
    for svi in &machine.svi {
        dans_un_vlan(&mut fichiers, machine, &svi.nom(None), svi);
    }
    fichiers
}

/// Les réglages réseau d'une machine. Les routes vont dans l'interface du
/// réseau où se trouve leur passerelle.
pub(crate) fn reglages_reseau(lab: &Lab, machine: &Machine) -> Vec<FichierReseau> {
    if machine.sorte == Sorte::Switch {
        return reglages_du_switch(lab, machine);
    }
    let mut fichiers = Vec::new();
    for interface in &machine.interfaces {
        let fichier = format!("{}.network", interface.nom);
        if interface.adresse.is_none() && interface.sous_interfaces.is_empty() {
            // L'image fait du DHCP sur eth0 : sur un câble du lab, ce serait
            // du bruit que personne n'a demandé.
            fichiers.push((fichier, None));
            continue;
        }
        let mut texte = lien(&interface.nom);
        match &interface.adresse {
            Some(a) => adresse(&mut texte, a, interface.passerelle.as_deref()),
            None => texte.push_str("ConfigureWithoutCarrier=yes\nLinkLocalAddressing=no\n"),
        }
        for sous in &interface.sous_interfaces {
            texte.push_str(&format!("VLAN={}\n", sous.nom(Some(&interface.nom))));
        }
        if let Some(a) = &interface.adresse {
            routes(&mut texte, machine, a);
        }
        fichiers.push((fichier, Some(texte)));
        for sous in &interface.sous_interfaces {
            dans_un_vlan(&mut fichiers, machine, &sous.nom(Some(&interface.nom)), sous);
        }
    }
    fichiers
}

const TRANSFERT: &str = "# Posé par Opn-Display : cette machine fait passer les paquets \
d'un réseau à l'autre.\nnet.ipv4.ip_forward = 1\n";

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Marche {
    /// Pas encore créée : elle le sera au premier lancement.
    Absente,
    Arretee,
    EnMarche,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EtatMachine {
    pub nom: String,
    pub marche: Marche,
    /// Ce qu'elle prend en mémoire, en octets, quand elle tourne.
    pub memoire: Option<u64>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EtatLab {
    pub lab: Lab,
    pub machines: Vec<EtatMachine>,
    /// Quand l'utilisateur l'a ouvert pour la dernière fois, en secondes
    /// depuis 1970. C'est l'app qui le sait, pas Incus.
    pub ouvert: Option<u64>,
}

fn instances(lab: &Lab) -> Result<Vec<Instance>, String> {
    let projet = projet(lab);
    if incus::projet_existe(&projet) {
        incus::instances(&projet)
    } else {
        Ok(Vec::new())
    }
}

fn etat_depuis(lab: &Lab, instances: &[Instance]) -> EtatLab {
    let machines = lab
        .machines
        .iter()
        .map(|m| {
            let instance = instances.iter().find(|i| i.nom == m.nom);
            EtatMachine {
                nom: m.nom.clone(),
                marche: match instance {
                    None => Marche::Absente,
                    Some(i) if i.en_marche => Marche::EnMarche,
                    Some(_) => Marche::Arretee,
                },
                memoire: instance.and_then(|i| i.memoire),
            }
        })
        .collect();
    EtatLab {
        lab: lab.clone(),
        machines,
        ouvert: None,
    }
}

/// Où en sont les machines du lab.
pub fn etat(lab: &Lab) -> Result<EtatLab, String> {
    Ok(etat_depuis(lab, &instances(lab)?))
}

/// Lance tout le lab. Les machines qui manquent sont créées d'abord, ce que
/// `avance` raconte.
pub fn lancer(lab: &Lab, avance: &mut dyn FnMut(&str)) -> Result<EtatLab, String> {
    let noms: Vec<&str> = lab.machines.iter().map(|m| m.nom.as_str()).collect();
    demarrer(lab, &noms, avance)
}

/// Démarre une seule machine, créée d'abord si elle manque.
pub fn demarrer_machine(
    lab: &Lab,
    nom: &str,
    avance: &mut dyn FnMut(&str),
) -> Result<EtatLab, String> {
    connue(lab, nom)?;
    demarrer(lab, &[nom], avance)
}

fn demarrer(lab: &Lab, noms: &[&str], avance: &mut dyn FnMut(&str)) -> Result<EtatLab, String> {
    let presentes = preparer(lab, avance)?;
    let a_demarrer: Vec<&str> = noms
        .iter()
        .copied()
        .filter(|nom| !presentes.iter().any(|i| i.nom == *nom && i.en_marche))
        .collect();
    if !a_demarrer.is_empty() {
        avance("Démarrage");
        let projet = projet(lab);
        let mut args = vec!["start"];
        args.extend(&a_demarrer);
        args.extend(["--project", projet.as_str()]);
        incus(&args).map_err(|e| format!("Le lab ne démarre pas : {e}"))?;
    }
    etat(lab)
}

/// Pose le projet, les câbles et les machines qui manquent. Rend les
/// machines telles qu'elles étaient avant.
fn preparer(lab: &Lab, avance: &mut dyn FnMut(&str)) -> Result<Vec<Instance>, String> {
    preparer_le_noyau(lab)?;
    let projet = projet(lab);
    if !incus::projet_existe(&projet) {
        incus::creer_projet(&projet)?;
    }
    let presentes = incus::instances(&projet)?;
    poser_les_cables(lab, &presentes)?;
    for machine in &lab.machines {
        if !presentes.iter().any(|i| i.nom == machine.nom) {
            avance(&format!("Création de {}", machine.nom));
            creer_machine(lab, machine)?;
        }
    }
    Ok(presentes)
}

/// Ce que le noyau doit savoir faire pour ce lab. Une machine du lab ne
/// peut pas charger un module elle-même : l'app le charge, puis essaie
/// pour de vrai, parce qu'un module intégré au noyau ne se voit pas.
fn preparer_le_noyau(lab: &Lab) -> Result<(), String> {
    let switch = lab.machines.iter().any(|m| m.sorte == Sorte::Switch);
    let interfaces_vlan = lab.machines.iter().any(|m| {
        !m.svi.is_empty() || m.interfaces.iter().any(|i| !i.sous_interfaces.is_empty())
    });
    let mut modules = vec!["-a"];
    if switch {
        modules.push("bridge");
    }
    if interfaces_vlan {
        modules.push("8021q");
    }
    if modules.len() == 1 {
        return Ok(());
    }
    // Sans modprobe, ou dans un noyau sans modules, l'essai qui suit le dira.
    let _ = systeme::lancer("modprobe", &modules);
    if switch {
        let mut creer = vec!["link", "add", ESSAI, "type", "bridge"];
        if lab.a_des_vlan() {
            creer.extend(["vlan_filtering", "1"]);
        }
        let refus = if lab.a_des_vlan() {
            "Le noyau de ce PC ne filtre pas les VLAN dans un pont : les switchs de ce lab ne \
             peuvent pas tourner."
        } else {
            "Le noyau de ce PC ne fait pas de pont : les switchs ne peuvent pas tourner."
        };
        essayer(&[&creer], refus)?;
    }
    if interfaces_vlan {
        let peer = format!("{ESSAI}b");
        essayer(
            &[
                &["link", "add", ESSAI, "type", "veth", "peer", "name", &peer],
                &["link", "add", "link", ESSAI, "name", "od-essai.1", "type", "vlan", "id", "1"],
            ],
            "Le noyau de ce PC ne fait pas d'interface VLAN (module 8021q) : les sous-interfaces \
             et les svi de ce lab ne peuvent pas tourner.",
        )?;
    }
    Ok(())
}

const ESSAI: &str = "od-essai";

/// Pose l'interface d'essai, puis la retire avec ce qui s'est posé dessus.
fn essayer(commandes: &[&[&str]], refus: &str) -> Result<(), String> {
    let _ = systeme::lancer("ip", &["link", "del", ESSAI]);
    let essai = commandes
        .iter()
        .try_for_each(|args| systeme::lancer("ip", args).map(|_| ()));
    let _ = systeme::lancer("ip", &["link", "del", ESSAI]);
    essai.map_err(|e| {
        if e.contains("Operation not permitted") {
            "Pour poser les câbles, l'app doit tourner en root sous Linux, pour l'instant.".to_string()
        } else {
            format!("{refus} ({})", e.trim())
        }
    })
}

/// Arrête toutes les machines du lab, proprement, puis de force pour celles
/// qui traînent.
pub fn arreter(lab: &Lab) -> Result<EtatLab, String> {
    let noms: Vec<String> = instances(lab)?
        .into_iter()
        .filter(|i| i.en_marche)
        .map(|i| i.nom)
        .collect();
    arreter_les(lab, &noms)?;
    etat(lab)
}

pub fn arreter_machine(lab: &Lab, nom: &str) -> Result<EtatLab, String> {
    connue(lab, nom)?;
    arreter_les(lab, &[nom.to_string()])?;
    etat(lab)
}

fn arreter_les(lab: &Lab, noms: &[String]) -> Result<(), String> {
    if noms.is_empty() {
        return Ok(());
    }
    let projet = projet(lab);
    let mut args: Vec<&str> = vec!["stop"];
    args.extend(noms.iter().map(String::as_str));
    args.extend(["--project", projet.as_str()]);
    let mut doucement = args.clone();
    doucement.extend(["--timeout", "20"]);
    if incus(&doucement).is_err() {
        args.push("--force");
        incus(&args).map_err(|e| format!("Le lab ne s'arrête pas : {e}"))?;
    }
    Ok(())
}

/// Lance une commande sh en root dans une machine qui tourne. Elle est
/// coupée dans la machine au bout de `secondes` : arrêter seulement incus
/// laisserait tourner un ping sans fin. Rend le code de sortie (124 si elle
/// a été coupée, rien si incus lui-même a dû être arrêté) et la sortie.
pub(crate) fn commande_dans(
    lab: &Lab,
    machine: &str,
    commande: &str,
    secondes: u64,
) -> Result<(Option<i32>, String), String> {
    let projet = projet(lab);
    let delai = secondes.to_string();
    systeme::lancer_borne(
        "incus",
        &[
            "exec",
            machine,
            "--project",
            &projet,
            "--",
            "timeout",
            "-k",
            "2",
            &delai,
            "sh",
            "-c",
            commande,
        ],
        std::time::Duration::from_secs(secondes + 10),
    )
}

/// Démarre le lab s'il ne tourne pas en entier, puis attend que chaque
/// machine ait fini de démarrer : avant, son réseau n'est pas encore posé
/// et un test ou une commande échouerait pour rien.
pub fn lancer_et_attendre(lab: &Lab, avance: &mut dyn FnMut(&str)) -> Result<(), String> {
    let en_marche = etat(lab)?
        .machines
        .iter()
        .all(|m| m.marche == Marche::EnMarche);
    if en_marche {
        return Ok(());
    }
    lancer(lab, avance)?;
    avance("Démarrage des machines");
    // Juste après le démarrage, systemctl ne joint pas encore systemd :
    // on réessaie. Une machine « degraded » a fini de démarrer aussi.
    let attente = "until systemctl is-system-running --wait >/dev/null 2>&1 \
                   || [ \"$(systemctl is-system-running 2>/dev/null)\" = degraded ]; \
                   do sleep 0.3; done";
    for machine in &lab.machines {
        let _ = commande_dans(lab, &machine.nom, attente, 30);
    }
    Ok(())
}

/// Arrête tout de suite les machines en marche. Pour la fermeture de l'app.
pub fn arreter_vite(lab: &Lab) {
    let projet = projet(lab);
    if incus::projet_existe(&projet) {
        let _ = incus(&["stop", "--all", "--force", "--project", &projet]);
    }
}

/// Remet les machines comme au premier lancement. Un lab qui tournait
/// repart.
pub fn remettre_a_zero(lab: &Lab, avance: &mut dyn FnMut(&str)) -> Result<EtatLab, String> {
    let projet = projet(lab);
    let presentes = instances(lab)?;
    let tournait = presentes.iter().any(|i| i.en_marche);
    for instance in &presentes {
        avance(&format!("Retrait de {}", instance.nom));
        incus(&["delete", &instance.nom, "--force", "--project", &projet])
            .map_err(|e| format!("{} ne se retire pas : {e}", instance.nom))?;
    }
    if tournait {
        lancer(lab, avance)
    } else {
        preparer(lab, avance)?;
        etat(lab)
    }
}

fn connue(lab: &Lab, nom: &str) -> Result<(), String> {
    if lab.machines.iter().any(|m| m.nom == nom) {
        Ok(())
    } else {
        Err(format!("{nom} n'est pas une machine de ce lab."))
    }
}

fn creer_machine(lab: &Lab, machine: &Machine) -> Result<(), String> {
    let projet = projet(lab);
    let nom = machine.nom.as_str();
    // Sans ce réglage, Incus relance au démarrage de WSL les machines qui
    // tournaient, avant que l'app n'ait reposé leurs câbles.
    incus(&[
        "create",
        IMAGE,
        nom,
        "--project",
        &projet,
        "-c",
        "boot.autostart=false",
    ])
    .map_err(|e| format!("{nom} ne se crée pas : {e}"))?;

    for interface in &machine.interfaces {
        if let Some(bout) = bout_branche(lab, nom, &interface.nom) {
            incus(&[
                "config",
                "device",
                "add",
                nom,
                &interface.nom,
                "nic",
                "nictype=physical",
                &format!("parent={bout}"),
                &format!("name={}", interface.nom),
                "--project",
                &projet,
            ])
            .map_err(|e| format!("Le câble de {nom} ne se branche pas : {e}"))?;
        }
    }
    for (fichier, contenu) in reglages_reseau(lab, machine) {
        let fichier = format!("{nom}/etc/systemd/network/{fichier}");
        match contenu {
            Some(contenu) => ecrire(&projet, &fichier, &contenu)?,
            None => {
                let _ = incus(&["file", "delete", &fichier, "--project", &projet]);
            }
        }
    }
    if machine.transfere {
        ecrire(
            &projet,
            &format!("{nom}/etc/sysctl.d/90-opn-display.conf"),
            TRANSFERT,
        )?;
    }
    Ok(())
}

/// Écrit un fichier dans une machine arrêtée.
fn ecrire(projet: &str, fichier: &str, contenu: &str) -> Result<(), String> {
    // Sans --mode, un fichier lu sur l'entrée naît en 0600, et
    // systemd-networkd ne peut plus le lire (mesuré).
    incus_avec(
        &[
            "file",
            "push",
            "-",
            fichier,
            "--project",
            projet,
            "--mode",
            "0644",
            "--uid",
            "0",
            "--gid",
            "0",
        ],
        contenu.as_bytes(),
    )
    .map(|_| ())
    .map_err(|e| format!("Le réglage {fichier} ne s'écrit pas : {e}"))
}

#[derive(Deserialize)]
struct Lien {
    ifname: String,
}

fn interfaces_ici() -> Result<Vec<String>, String> {
    let liste = systeme::lancer("ip", &["-j", "link", "show"])?;
    let liens: Vec<Lien> = serde_json::from_str(&liste)
        .map_err(|e| format!("La liste des interfaces est illisible : {e}"))?;
    Ok(liens.into_iter().map(|l| l.ifname).collect())
}

/// Les câbles qui manquent : ceux dont un bout n'est ni ici, ni dans une
/// machine qui tourne. Après un redémarrage de WSL, ils manquent tous.
pub(crate) fn cables_manquants(lab: &Lab, presentes: &[Instance], ici: &[String]) -> Vec<Paire> {
    let tourne = |machine: &str| presentes.iter().any(|i| i.nom == machine && i.en_marche);
    let la = |bout: &str| ici.iter().any(|nom| nom == bout);
    lab.cables
        .iter()
        .enumerate()
        .filter_map(|(rang, cable)| {
            let paire = paire(lab, rang);
            let manque = (!tourne(&cable.de.machine) && !la(&paire.de))
                || (!tourne(&cable.vers.machine) && !la(&paire.vers));
            manque.then_some(paire)
        })
        .collect()
}

fn poser_les_cables(lab: &Lab, presentes: &[Instance]) -> Result<(), String> {
    for paire in cables_manquants(lab, presentes, &interfaces_ici()?) {
        systeme::lancer(
            "ip",
            &[
                "link",
                "add",
                &paire.de,
                "address",
                &paire.mac_de,
                "type",
                "veth",
                "peer",
                "name",
                &paire.vers,
                "address",
                &paire.mac_vers,
            ],
        )
        .map_err(|e| {
            if e.contains("Operation not permitted") {
                "Pour poser les câbles, l'app doit tourner en root sous Linux, pour l'instant."
                    .to_string()
            } else {
                format!("Un câble ne se pose pas : {e}")
            }
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(nom: &str, en_marche: bool) -> Instance {
        Instance {
            nom: nom.into(),
            en_marche,
            memoire: None,
        }
    }

    #[test]
    fn le_premier_lab_tient_debout() {
        let lab = premier_lab();
        for cable in &lab.cables {
            for bout in [&cable.de, &cable.vers] {
                let machine = lab.machines.iter().find(|m| m.nom == bout.machine);
                assert!(
                    machine.is_some_and(|m| m.interfaces.iter().any(|i| i.nom == bout.interface)),
                    "{}:{} n'existe pas",
                    bout.machine,
                    bout.interface
                );
            }
        }
        assert_eq!(projet(&lab), "opn-display-premier-lab");
    }

    #[test]
    fn les_cables_ont_des_noms_courts_et_fixes() {
        let lab = premier_lab();
        let paire = paire(&lab, 1);
        assert_eq!(paire.de, "od1-c2a");
        assert_eq!(paire.vers, "od1-c2b");
        assert_eq!(paire.mac_de, "02:4f:44:01:02:01");
        assert!(paire.de.len() <= 15);
        assert_eq!(
            bout_branche(&lab, "routeur", "eth1").as_deref(),
            Some("od1-c2a")
        );
        assert_eq!(
            bout_branche(&lab, "pc2", "eth0").as_deref(),
            Some("od1-c2b")
        );
        assert_eq!(bout_branche(&lab, "pc2", "eth1"), None);
    }

    fn fichier<'a>(fichiers: &'a [FichierReseau], nom: &str) -> Option<&'a str> {
        fichiers
            .iter()
            .find(|(f, _)| f == nom)
            .unwrap_or_else(|| panic!("{nom} n'est pas réglé"))
            .1
            .as_deref()
    }

    #[test]
    fn ecrit_le_reglage_reseau() {
        let mut lab = premier_lab();
        lab.machines[0].interfaces.push(Interface {
            nom: "eth1".into(),
            ..Interface::default()
        });
        let fichiers = reglages_reseau(&lab, &lab.machines[0]);
        let eth0 = fichier(&fichiers, "eth0.network").unwrap();
        assert!(eth0.contains("Name=eth0\n"));
        assert!(eth0.contains("Address=10.0.1.10/24\n"));
        assert!(eth0.contains("Gateway=10.0.1.1\n"));
        assert!(eth0.contains("RequiredForOnline=no\n"));
        assert_eq!(fichier(&fichiers, "eth1.network"), None);
        let routeur = reglages_reseau(&lab, &lab.machines[1]);
        assert!(!fichier(&routeur, "eth1.network").unwrap().contains("Gateway"));
    }

    #[test]
    fn une_sous_interface_a_son_reglage_et_le_parent_la_porte() {
        let mut lab = premier_lab();
        let routeur = &mut lab.machines[1];
        routeur.interfaces[0].adresse = None;
        routeur.interfaces[0].sous_interfaces = vec![SurVlan {
            vlan: 10,
            adresse: "10.0.10.1/24".into(),
            passerelle: None,
        }];
        routeur.routes = vec![Route {
            destination: "10.0.30.0/24".into(),
            passerelle: "10.0.10.254".into(),
        }];
        let fichiers = reglages_reseau(&lab, &lab.machines[1]);
        let eth0 = fichier(&fichiers, "eth0.network").unwrap();
        assert!(eth0.contains("LinkLocalAddressing=no\nVLAN=eth0.10\n"));
        assert!(!eth0.contains("Address="));
        let netdev = fichier(&fichiers, "eth0.10.netdev").unwrap();
        assert!(netdev.contains("Name=eth0.10\nKind=vlan\n\n[VLAN]\nId=10\n"));
        let reseau = fichier(&fichiers, "eth0.10.network").unwrap();
        assert!(reseau.contains("Address=10.0.10.1/24\n"));
        assert!(reseau.contains("[Route]\nDestination=10.0.30.0/24\nGateway=10.0.10.254\n"));
    }

    fn switch(lab: &mut Lab) -> &mut Machine {
        let mut sw = lab.machines[1].clone();
        sw.nom = "sw1".into();
        sw.sorte = Sorte::Switch;
        sw.transfere = false;
        sw.routes.clear();
        sw.ports = Some(24);
        sw.interfaces = vec![
            Interface {
                nom: "swp1".into(),
                vlan: Some(VlanPort::Acces { vlan: 10 }),
                ..Interface::default()
            },
            Interface {
                nom: "swp25".into(),
                vlan: Some(VlanPort::Trunk { vlans: vec![10, 20] }),
                ..Interface::default()
            },
            Interface {
                nom: "swp2".into(),
                ..Interface::default()
            },
        ];
        lab.machines.push(sw);
        lab.machines.last_mut().unwrap()
    }

    #[test]
    fn les_ports_d_un_switch_entrent_dans_son_pont_avec_stp() {
        let mut lab = premier_lab();
        let sw = switch(&mut lab);
        for port in &mut sw.interfaces {
            port.vlan = None;
        }
        sw.priorite_stp = Some(4096);
        let sw = lab.machines.last().unwrap();
        assert!(!lab.a_des_vlan());
        let fichiers = reglages_reseau(&lab, sw);
        let port = fichier(&fichiers, "swp1.network").unwrap();
        assert!(port.contains("Name=swp1\n"));
        assert!(port.contains("Bridge=br0\n"));
        assert!(!port.contains("Address"));
        assert!(!port.contains("[BridgeVLAN]"));
        let pont = fichier(&fichiers, "br0.netdev").unwrap();
        assert!(pont.contains("Kind=bridge\n\n[Bridge]\nSTP=yes\n"));
        assert!(pont.contains("HelloTimeSec=2\nMaxAgeSec=6\nForwardDelaySec=4\n"));
        assert!(pont.contains("Priority=4096\n"));
        assert!(!pont.contains("VLANFiltering"));
        assert!(fichier(&fichiers, "br0.network").unwrap().contains("Name=br0"));
    }

    #[test]
    fn un_switch_a_vlan_filtre_ses_ports_comme_bridge_vlan() {
        let mut lab = premier_lab();
        let sw = switch(&mut lab);
        sw.svi = vec![SurVlan {
            vlan: 10,
            adresse: "10.0.10.2/24".into(),
            passerelle: Some("10.0.10.1".into()),
        }];
        let sw = lab.machines.last().unwrap();
        let fichiers = reglages_reseau(&lab, sw);
        assert!(fichier(&fichiers, "br0.netdev").unwrap().contains("VLANFiltering=yes\n"));
        assert!(
            fichier(&fichiers, "swp1.network")
                .unwrap()
                .contains("[BridgeVLAN]\nPVID=10\nEgressUntagged=10\n")
        );
        assert!(
            fichier(&fichiers, "swp25.network")
                .unwrap()
                .contains("[BridgeVLAN]\nPVID=1\nEgressUntagged=1\nVLAN=10\nVLAN=20\n")
        );
        assert!(
            fichier(&fichiers, "swp2.network")
                .unwrap()
                .contains("[BridgeVLAN]\nPVID=1\nEgressUntagged=1\n")
        );
        let pont = fichier(&fichiers, "br0.network").unwrap();
        assert!(pont.contains("VLAN=vlan10\n"));
        assert!(pont.contains("[BridgeVLAN]\nPVID=no\nVLAN=10\n"));
        assert!(fichier(&fichiers, "vlan10.netdev").unwrap().contains("Id=10\n"));
        let svi = fichier(&fichiers, "vlan10.network").unwrap();
        assert!(svi.contains("Address=10.0.10.2/24\nGateway=10.0.10.1\n"));
    }

    #[test]
    fn range_et_relit_les_labs() {
        let dossier = std::env::temp_dir().join(format!("opn-display-labs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dossier);
        assert!(labs_ranges(&dossier).is_empty());
        let deux = baptiser(premier_lab(), 3);
        let trois = baptiser(premier_lab(), 2);
        ranger(&dossier, &deux).unwrap();
        ranger(&dossier, &trois).unwrap();
        fs::write(dossier.join("abime.json"), "{").unwrap();
        let lus = labs_ranges(&dossier);
        assert_eq!(
            lus.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            ["lab-2", "lab-3"]
        );
        assert_eq!(lus[1], deux);
        oublier(&dossier, &deux);
        assert_eq!(labs_ranges(&dossier).len(), 1);
        let _ = fs::remove_dir_all(&dossier);
    }

    #[test]
    fn donne_le_plus_petit_numero_libre() {
        assert_eq!(numero_libre(&[]), Some(2));
        let labs = [baptiser(premier_lab(), 2), baptiser(premier_lab(), 4)];
        assert_eq!(numero_libre(&labs), Some(3));
        assert_eq!(paire(&labs[1], 9).de, "od4-c10a");
    }

    #[test]
    fn une_route_va_dans_le_reseau_de_sa_passerelle() {
        let mut lab = premier_lab();
        lab.machines[1].routes = vec![Route {
            destination: "10.0.3.0/24".into(),
            passerelle: "10.0.2.2".into(),
        }];
        let fichiers = reglages_reseau(&lab, &lab.machines[1]);
        assert!(!fichier(&fichiers, "eth0.network").unwrap().contains("[Route]"));
        assert!(
            fichier(&fichiers, "eth1.network")
                .unwrap()
                .contains("[Route]\nDestination=10.0.3.0/24\nGateway=10.0.2.2\n")
        );
    }

    #[test]
    fn retrouve_les_cables_qui_manquent() {
        let lab = premier_lab();
        let tous: Vec<String> = ["od1-c1a", "od1-c1b", "od1-c2a", "od1-c2b"]
            .map(String::from)
            .to_vec();
        let arretees = [
            instance("pc1", false),
            instance("routeur", false),
            instance("pc2", false),
        ];
        assert!(cables_manquants(&lab, &arretees, &tous).is_empty());
        assert_eq!(cables_manquants(&lab, &arretees, &[]).len(), 2);

        // pc1 tourne : son bout est chez lui, l'autre doit être ici.
        let pc1 = [
            instance("pc1", true),
            instance("routeur", false),
            instance("pc2", false),
        ];
        let sans_pc1: Vec<String> = tous[1..].to_vec();
        assert!(cables_manquants(&lab, &pc1, &sans_pc1).is_empty());
        let manquants = cables_manquants(&lab, &pc1, &tous[2..]);
        assert_eq!(manquants, vec![paire(&lab, 0)]);
    }

    #[test]
    fn dit_l_etat_de_chaque_machine() {
        let lab = premier_lab();
        let etat = etat_depuis(
            &lab,
            &[
                Instance {
                    nom: "pc1".into(),
                    en_marche: true,
                    memoire: Some(14_000_000),
                },
                instance("routeur", false),
            ],
        );
        let marches: Vec<Marche> = etat.machines.iter().map(|m| m.marche).collect();
        assert_eq!(
            marches,
            [Marche::EnMarche, Marche::Arretee, Marche::Absente]
        );
        assert_eq!(etat.machines[0].memoire, Some(14_000_000));
    }
}
