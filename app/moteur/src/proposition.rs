//! Un lab que l'IA propose : ce qu'elle décrit, vérifié par l'app, puis posé
//! sur le schéma. L'IA ne nomme pas les interfaces : l'app les déduit, eth0,
//! eth1… dans l'ordre des câbles, et swp1, swp2… pour les ports d'un switch.

use std::collections::{BTreeSet, HashMap};
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::lab::{
    self, Bout, Cable, Interface, Lab, MEMOIRE_CONTENEUR, MODELES_DE_SWITCH, Machine,
    PORTS_PAR_DEFAUT, Route, Sorte, SurVlan, VLAN_PAR_DEFAUT, VlanDuLab, VlanPort,
};
use crate::reseau::Adresse;

/// Assez pour un lab de cours, et un schéma qui reste lisible.
pub const MACHINES_MAX: usize = 12;
const INTERFACES_MAX: usize = 8;
/// Un nom de machine devient son nom d'hôte.
const NOM_MAX: usize = 15;
/// 802.1Q réserve 0 et 4095.
const VLAN_MAX: u16 = 4094;
/// La priorité STP se règle par pas de 4096 : les bits du dessous portent le
/// numéro du VLAN (802.1t).
const PAS_DE_PRIORITE: u16 = 4096;
const PRIORITE_MAX: u16 = 61440;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Proposition {
    pub nom: String,
    #[serde(default)]
    pub machines: Vec<MachineProposee>,
    #[serde(default)]
    pub cables: Vec<CablePropose>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MachineProposee {
    pub nom: String,
    pub sorte: String,
    /// La passerelle par défaut.
    #[serde(default)]
    pub passerelle: Option<String>,
    #[serde(default)]
    pub routes: Vec<Route>,
    /// Un switch : 8, 24 ou 48 ports en cuivre.
    #[serde(default)]
    pub ports: Option<u16>,
    /// Un switch de niveau 3 : son adresse dans chaque VLAN qu'il route.
    #[serde(default)]
    pub svi: Vec<SurVlan>,
    /// La priorité STP d'un switch.
    #[serde(default)]
    pub priorite: Option<u16>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BoutPropose {
    pub machine: String,
    #[serde(default)]
    pub adresse: Option<String>,
    /// Sur un switch : le numéro du port, 1 pour swp1.
    #[serde(default)]
    pub port: Option<u16>,
    /// Sur un switch : le VLAN d'accès du port.
    #[serde(default)]
    pub vlan: Option<u16>,
    /// Sur un switch : les VLAN d'un trunk.
    #[serde(default)]
    pub vlans: Vec<u16>,
    /// Sur un routeur relié à un trunk : une sous-interface par VLAN.
    #[serde(default)]
    pub sous_interfaces: Vec<SurVlan>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CablePropose {
    pub de: BoutPropose,
    pub vers: BoutPropose,
}

/// Vérifie la proposition et en fait un lab, posé sur le schéma. Chaque
/// refus dit quoi corriger : il repart vers l'IA.
pub fn construire(proposition: &Proposition) -> Result<Lab, String> {
    let nom = proposition.nom.trim();
    if nom.is_empty() {
        return Err("Le lab n'a pas de nom.".into());
    }
    let nombre = proposition.machines.len();
    if nombre == 0 {
        return Err("Le lab n'a aucune machine.".into());
    }
    if nombre > MACHINES_MAX {
        return Err(format!(
            "{nombre} machines, c'est trop : {MACHINES_MAX} au plus."
        ));
    }
    let mut machines: Vec<Machine> = Vec::new();
    for proposee in &proposition.machines {
        machines.push(machine(proposee, &machines)?);
    }

    // Les ports demandés passent avant ceux que l'app choisit.
    let mut reserves: HashMap<String, Vec<u16>> = HashMap::new();
    for propose in &proposition.cables {
        for bout in [&propose.de, &propose.vers] {
            if let Some(port) = bout.port {
                reserves
                    .entry(bout.machine.trim().to_string())
                    .or_default()
                    .push(port);
            }
        }
    }
    let mut cables = Vec::new();
    for propose in &proposition.cables {
        let (de, vers) = (propose.de.machine.trim(), propose.vers.machine.trim());
        if de == vers {
            return Err(format!("Un câble relie {de} à elle-même."));
        }
        let sorte = |nom: &str| machines.iter().find(|m| m.nom == nom).map(|m| m.sorte);
        let (sorte_de, sorte_vers) = (sorte(de), sorte(vers));
        let de = brancher(&mut machines, &propose.de, sorte_vers, &reserves)?;
        let vers = brancher(&mut machines, &propose.vers, sorte_de, &reserves)?;
        cables.push(Cable {
            de,
            vers,
            reseau: None,
        });
    }
    adresses_uniques(&machines)?;
    let mut domaines = Domaines::calculer(&machines, &cables)?;
    let vlans = !vlans_utilises(&machines).is_empty();
    for cable in &mut cables {
        cable.reseau = domaines.etiquette(&machines, cable, vlans);
    }

    for proposee in &proposition.machines {
        let nom = proposee.nom.trim();
        let passerelle = proposee
            .passerelle
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        if let Some(passerelle) = passerelle {
            let (ip, lieu) =
                domaines.passerelle_valide(&machines, nom, passerelle, "La passerelle")?;
            poser_la_passerelle(&mut machines, nom, &lieu, ip);
        }
        let mut routes = Vec::new();
        for route in &proposee.routes {
            let destination = Adresse::lire(&route.destination).ok_or_else(|| {
                format!(
                    "La destination {} d'une route de {nom} n'est pas un réseau avec son masque, comme 10.0.3.0/24.",
                    route.destination
                )
            })?;
            if destination.reseau() != destination {
                return Err(format!(
                    "La destination {destination} d'une route de {nom} doit être un réseau : {}.",
                    destination.reseau()
                ));
            }
            let (ip, _) = domaines.passerelle_valide(
                &machines,
                nom,
                route.passerelle.trim(),
                "La passerelle d'une route",
            )?;
            routes.push(Route {
                destination: destination.to_string(),
                passerelle: ip.to_string(),
            });
        }
        if let Some(machine) = machines.iter_mut().find(|m| m.nom == nom) {
            machine.routes = routes;
        }
    }

    let legende = domaines.legende(&machines);
    placer(&mut machines, &cables);
    Ok(Lab {
        id: String::new(),
        nom: nom.to_string(),
        machines,
        cables,
        numero: 0,
        vlans: legende,
    })
}

fn machine(proposee: &MachineProposee, deja: &[Machine]) -> Result<Machine, String> {
    let nom = proposee.nom.trim().to_string();
    valider_nom(&nom)?;
    if deja.iter().any(|m| m.nom == nom) {
        return Err(format!("Deux machines s'appellent {nom}."));
    }
    let sorte = lire_sorte(&proposee.sorte, &nom)?;
    let switch = sorte == Sorte::Switch;
    if !switch
        && (proposee.ports.is_some() || !proposee.svi.is_empty() || proposee.priorite.is_some())
    {
        return Err(format!(
            "{nom} n'est pas un switch : ports, svi et priorite ne vont qu'aux switchs."
        ));
    }
    if let Some(ports) = proposee.ports
        && !MODELES_DE_SWITCH.contains(&ports)
    {
        return Err(format!(
            "{nom} : un switch a 8, 24 ou 48 ports en cuivre, pas {ports}."
        ));
    }
    if let Some(priorite) = proposee.priorite
        && (priorite % PAS_DE_PRIORITE != 0 || priorite > PRIORITE_MAX)
    {
        return Err(format!(
            "La priorité STP de {nom}, {priorite}, se règle par pas de {PAS_DE_PRIORITE}, de 0 à {PRIORITE_MAX}."
        ));
    }
    let mut svi: Vec<SurVlan> = Vec::new();
    for propose in &proposee.svi {
        let vlan = valider_vlan(propose.vlan, &nom)?;
        if svi.iter().any(|s| s.vlan == vlan) {
            return Err(format!("{nom} a deux interfaces dans le VLAN {vlan}."));
        }
        svi.push(SurVlan {
            vlan,
            adresse: lire_adresse(&propose.adresse, &nom)?,
            passerelle: None,
        });
    }
    Ok(Machine {
        transfere: sorte == Sorte::Routeur || !svi.is_empty(),
        nom,
        sorte,
        x: 0.0,
        y: 0.0,
        interfaces: Vec::new(),
        routes: Vec::new(),
        memoire_prevue: MEMOIRE_CONTENEUR,
        ports: switch.then(|| proposee.ports.unwrap_or(PORTS_PAR_DEFAUT)),
        svi,
        priorite_stp: proposee.priorite,
    })
}

/// Retire une machine du lab proposé, avec ses câbles, les ports qu'ils
/// prenaient en face, et les passerelles et les routes qui passaient par
/// elle.
pub fn retirer(lab: &Lab, nom: &str) -> Lab {
    let mut lab = lab.clone();
    let partantes: Vec<Ipv4Addr> = lab
        .machines
        .iter()
        .filter(|m| m.nom == nom)
        .flat_map(adresses_de)
        .map(|(_, a)| a.ip)
        .collect();
    let (partis, restes): (Vec<Cable>, Vec<Cable>) = lab
        .cables
        .into_iter()
        .partition(|c| c.de.machine == nom || c.vers.machine == nom);
    lab.cables = restes;
    lab.machines.retain(|m| m.nom != nom);
    let passe_par_elle = |ip: &str| ip.parse().is_ok_and(|ip| partantes.contains(&ip));
    for machine in &mut lab.machines {
        machine.interfaces.retain(|i| {
            !partis.iter().any(|c| {
                [&c.de, &c.vers]
                    .iter()
                    .any(|b| b.machine == machine.nom && b.interface == i.nom)
            })
        });
        let passerelles = machine.interfaces.iter_mut().flat_map(|i| {
            std::iter::once(&mut i.passerelle)
                .chain(i.sous_interfaces.iter_mut().map(|s| &mut s.passerelle))
        });
        for passerelle in passerelles.chain(machine.svi.iter_mut().map(|s| &mut s.passerelle)) {
            if passerelle.as_deref().is_some_and(passe_par_elle) {
                *passerelle = None;
            }
        }
        machine.routes.retain(|r| !passe_par_elle(&r.passerelle));
    }
    match Domaines::calculer(&lab.machines, &lab.cables) {
        Ok(mut domaines) => lab.vlans = domaines.legende(&lab.machines),
        // Retirer un switch du milieu coupe un VLAN en deux : le lab devient
        // faux, et l'IA le corrigera en repartant de lui.
        Err(_) => {
            let utilises = vlans_utilises(&lab.machines);
            lab.vlans.retain(|v| utilises.contains(&v.id));
        }
    }
    placer(&mut lab.machines, &lab.cables);
    lab
}

/// Le lab proposé, écrit comme l'IA l'écrit, pour qu'elle reparte de ce que
/// voit l'utilisateur : il a pu retirer des machines depuis.
pub fn en_proposition(lab: &Lab) -> Proposition {
    let sans_passerelle = |s: &SurVlan| SurVlan {
        passerelle: None,
        ..s.clone()
    };
    let propose = |bout: &Bout| {
        let machine = lab.machines.iter().find(|m| m.nom == bout.machine);
        let interface = machine.and_then(|m| m.interfaces.iter().find(|i| i.nom == bout.interface));
        let switch = machine.is_some_and(|m| m.sorte == Sorte::Switch);
        let vlan = interface.and_then(|i| i.vlan.as_ref());
        BoutPropose {
            machine: bout.machine.clone(),
            adresse: interface.and_then(|i| i.adresse.clone()),
            port: switch.then(|| lab::numero_de_port(&bout.interface)).flatten(),
            vlan: match vlan {
                Some(VlanPort::Acces { vlan }) => Some(*vlan),
                _ => None,
            },
            vlans: VlanPort::etiquetes(vlan).to_vec(),
            sous_interfaces: interface
                .map(|i| i.sous_interfaces.iter().map(sans_passerelle).collect())
                .unwrap_or_default(),
        }
    };
    Proposition {
        nom: lab.nom.clone(),
        machines: lab
            .machines
            .iter()
            .map(|m| MachineProposee {
                nom: m.nom.clone(),
                sorte: m.sorte.mot().into(),
                passerelle: m
                    .interfaces
                    .iter()
                    .flat_map(|i| {
                        std::iter::once(&i.passerelle)
                            .chain(i.sous_interfaces.iter().map(|s| &s.passerelle))
                    })
                    .chain(m.svi.iter().map(|s| &s.passerelle))
                    .find_map(|p| p.clone()),
                routes: m.routes.clone(),
                ports: m.ports,
                svi: m.svi.iter().map(sans_passerelle).collect(),
                priorite: m.priorite_stp,
            })
            .collect(),
        cables: lab
            .cables
            .iter()
            .map(|c| CablePropose {
                de: propose(&c.de),
                vers: propose(&c.vers),
            })
            .collect(),
    }
}

fn valider_nom(nom: &str) -> Result<(), String> {
    let bon = !nom.is_empty()
        && nom.len() <= NOM_MAX
        && nom.starts_with(|c: char| c.is_ascii_lowercase())
        && !nom.ends_with('-')
        && nom
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if bon {
        Ok(())
    } else {
        Err(format!(
            "« {nom} » ne peut pas nommer une machine : des minuscules sans accent, des chiffres \
             et des tirets, {NOM_MAX} au plus, en commençant par une lettre."
        ))
    }
}

fn lire_sorte(texte: &str, machine: &str) -> Result<Sorte, String> {
    match texte.trim().to_lowercase().as_str() {
        "poste" => Ok(Sorte::Poste),
        "serveur" => Ok(Sorte::Serveur),
        "routeur" => Ok(Sorte::Routeur),
        "switch" => Ok(Sorte::Switch),
        "pare-feu" | "parefeu" | "firewall" => Err(format!(
            "{machine} : les pare-feu n'existent pas encore dans l'app. À cette étape : poste, \
             serveur, routeur ou switch. Un routeur Debian peut filtrer avec nftables."
        )),
        autre => Err(format!(
            "{machine} : « {autre} » n'est pas une sorte de machine. À cette étape : poste, \
             serveur, routeur ou switch."
        )),
    }
}

fn valider_vlan(vlan: u16, machine: &str) -> Result<u16, String> {
    if (1..=VLAN_MAX).contains(&vlan) {
        Ok(vlan)
    } else {
        Err(format!(
            "{machine} : le VLAN {vlan} n'existe pas, un VLAN va de 1 à {VLAN_MAX}."
        ))
    }
}

/// Une adresse avec son masque, ni celle du réseau ni celle de diffusion.
fn lire_adresse(texte: &str, machine: &str) -> Result<String, String> {
    let texte = texte.trim();
    let lue = Adresse::lire(texte).ok_or_else(|| {
        format!("{texte}, sur {machine}, n'est pas une adresse avec son masque, comme 10.0.1.10/24.")
    })?;
    if !(8..=30).contains(&lue.masque) {
        return Err(format!(
            "Le masque de {texte}, sur {machine}, doit aller de /8 à /30."
        ));
    }
    if lue.reservee() {
        return Err(format!(
            "{texte}, sur {machine}, est l'adresse du réseau ou celle de diffusion : prends-en une autre."
        ));
    }
    Ok(lue.to_string())
}

/// Le premier port libre d'un switch : un SFP+ pour un autre switch ou un
/// routeur, comme les liaisons montantes d'un vrai switch, un port en
/// cuivre pour un poste ou un serveur.
fn port_libre(machine: &Machine, autre: Option<Sorte>, reserves: &[u16]) -> Option<u16> {
    let cuivre = machine.ports_cuivre();
    let tous = cuivre + machine.ports_sfp();
    let liaison = matches!(autre, Some(Sorte::Switch | Sorte::Routeur));
    let ordre: Vec<u16> = if liaison {
        (cuivre + 1..=tous).chain(1..=cuivre).collect()
    } else {
        (1..=tous).collect()
    };
    ordre.into_iter().find(|&n| {
        !reserves.contains(&n)
            && !machine
                .interfaces
                .iter()
                .any(|i| lab::numero_de_port(&i.nom) == Some(n))
    })
}

fn brancher(
    machines: &mut [Machine],
    bout: &BoutPropose,
    autre: Option<Sorte>,
    reserves: &HashMap<String, Vec<u16>>,
) -> Result<Bout, String> {
    let nom = bout.machine.trim();
    let machine = machines
        .iter_mut()
        .find(|m| m.nom == nom)
        .ok_or_else(|| format!("Un câble mène à {nom}, qui n'est pas dans le lab."))?;
    let adresse = bout
        .adresse
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    if machine.sorte == Sorte::Switch {
        if let Some(adresse) = adresse {
            return Err(format!(
                "Un port de switch n'a pas d'adresse : retire {adresse} de {nom}. Pour router entre \
                 les VLAN, donne-lui des svi."
            ));
        }
        if !bout.sous_interfaces.is_empty() {
            return Err(format!(
                "Un port de switch n'a pas de sous-interface : sur {nom}, c'est un trunk, avec vlans."
            ));
        }
        let tous = machine.ports_cuivre() + machine.ports_sfp();
        let numero = match bout.port {
            Some(numero) => {
                if machine.type_de_port(numero).is_none() {
                    return Err(format!(
                        "{nom} n'a pas de port swp{numero} : ses ports vont de swp1 à swp{tous}."
                    ));
                }
                if machine
                    .interfaces
                    .iter()
                    .any(|i| lab::numero_de_port(&i.nom) == Some(numero))
                {
                    return Err(format!("swp{numero} de {nom} a déjà un câble."));
                }
                numero
            }
            None => {
                let reserves = reserves.get(nom).map(Vec::as_slice).unwrap_or_default();
                port_libre(machine, autre, reserves)
                    .ok_or_else(|| format!("{nom} n'a plus de port libre : {tous} au plus."))?
            }
        };
        let vlan = match (bout.vlan, bout.vlans.is_empty()) {
            (Some(_), false) => {
                return Err(format!(
                    "Un port de {nom} est soit en accès (vlan), soit en trunk (vlans), pas les deux."
                ));
            }
            (Some(vlan), true) => {
                let vlan = valider_vlan(vlan, nom)?;
                (vlan != VLAN_PAR_DEFAUT).then_some(VlanPort::Acces { vlan })
            }
            (None, false) => {
                let mut vlans = Vec::new();
                for &vlan in &bout.vlans {
                    if valider_vlan(vlan, nom)? == VLAN_PAR_DEFAUT {
                        return Err(format!(
                            "Le VLAN 1 passe déjà sans étiquette sur un trunk : retire-le des vlans de {nom}."
                        ));
                    }
                    vlans.push(vlan);
                }
                vlans.sort_unstable();
                vlans.dedup();
                Some(VlanPort::Trunk { vlans })
            }
            (None, true) => None,
        };
        let interface = lab::nom_de_port(numero);
        machine.interfaces.push(Interface {
            nom: interface.clone(),
            vlan,
            ..Interface::default()
        });
        return Ok(Bout {
            machine: machine.nom.clone(),
            interface,
        });
    }

    if bout.port.is_some() || bout.vlan.is_some() || !bout.vlans.is_empty() {
        return Err(format!(
            "port, vlan et vlans se donnent du côté du switch, pas de {nom}."
        ));
    }
    if machine.interfaces.len() >= INTERFACES_MAX {
        return Err(format!("{nom} a trop de câbles : {INTERFACES_MAX} au plus."));
    }
    let adresse = adresse.map(|a| lire_adresse(a, nom)).transpose()?;
    let interface = format!("eth{}", machine.interfaces.len());
    let mut sous_interfaces: Vec<SurVlan> = Vec::new();
    for propose in &bout.sous_interfaces {
        let vlan = valider_vlan(propose.vlan, nom)?;
        if sous_interfaces.iter().any(|s| s.vlan == vlan) {
            return Err(format!(
                "{nom} a deux sous-interfaces {interface}.{vlan}."
            ));
        }
        sous_interfaces.push(SurVlan {
            vlan,
            adresse: lire_adresse(&propose.adresse, nom)?,
            passerelle: None,
        });
    }
    machine.interfaces.push(Interface {
        nom: interface.clone(),
        adresse,
        sous_interfaces,
        ..Interface::default()
    });
    Ok(Bout {
        machine: machine.nom.clone(),
        interface,
    })
}

/// Les VLAN que le lab emploie, le VLAN 1 compris s'il est réglé à la main.
pub fn vlans_utilises(machines: &[Machine]) -> BTreeSet<u16> {
    let mut vlans = BTreeSet::new();
    for machine in machines {
        vlans.extend(machine.svi.iter().map(|s| s.vlan));
        for interface in &machine.interfaces {
            vlans.extend(interface.sous_interfaces.iter().map(|s| s.vlan));
            match &interface.vlan {
                Some(VlanPort::Acces { vlan }) => {
                    vlans.insert(*vlan);
                }
                Some(VlanPort::Trunk { vlans: portes }) => vlans.extend(portes),
                None => {}
            }
        }
    }
    vlans
}

/// Là où une adresse prend place dans le réseau de niveau 2.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Lieu {
    /// Le VLAN d'un switch : ses ports dans ce VLAN, et son svi.
    Vlan(String, u16),
    /// Ce qui passe sans étiquette par l'interface d'une machine.
    Interface(String, String),
    /// Une sous-interface : machine, interface, VLAN.
    Sous(String, String, u16),
}

/// Une adresse du lab, là où elle est.
struct Point<'a> {
    machine: &'a Machine,
    lieu: Lieu,
    adresse: Adresse,
}

/// Les adresses d'une machine, et le nom de l'interface qui porte chacune.
fn adresses_de(machine: &Machine) -> Vec<(String, Adresse)> {
    let mut adresses = Vec::new();
    for interface in &machine.interfaces {
        if let Some(a) = interface.adresse.as_deref().and_then(Adresse::lire) {
            adresses.push((interface.nom.clone(), a));
        }
        for sous in &interface.sous_interfaces {
            if let Some(a) = Adresse::lire(&sous.adresse) {
                adresses.push((sous.nom(Some(&interface.nom)), a));
            }
        }
    }
    for svi in &machine.svi {
        if let Some(a) = Adresse::lire(&svi.adresse) {
            adresses.push((svi.nom(None), a));
        }
    }
    adresses
}

fn points(machines: &[Machine]) -> Vec<Point<'_>> {
    let mut points = Vec::new();
    for machine in machines {
        for interface in &machine.interfaces {
            if let Some(a) = interface.adresse.as_deref().and_then(Adresse::lire) {
                points.push(Point {
                    machine,
                    lieu: Lieu::Interface(machine.nom.clone(), interface.nom.clone()),
                    adresse: a,
                });
            }
            for sous in &interface.sous_interfaces {
                if let Some(a) = Adresse::lire(&sous.adresse) {
                    points.push(Point {
                        machine,
                        lieu: Lieu::Sous(machine.nom.clone(), interface.nom.clone(), sous.vlan),
                        adresse: a,
                    });
                }
            }
        }
        for svi in &machine.svi {
            if let Some(a) = Adresse::lire(&svi.adresse) {
                points.push(Point {
                    machine,
                    lieu: Lieu::Vlan(machine.nom.clone(), svi.vlan),
                    adresse: a,
                });
            }
        }
    }
    points
}

fn adresses_uniques(machines: &[Machine]) -> Result<(), String> {
    let mut vues: HashMap<Ipv4Addr, &str> = HashMap::new();
    for point in points(machines) {
        if let Some(autre) = vues.insert(point.adresse.ip, &point.machine.nom) {
            return Err(format!(
                "{} est donnée deux fois, à {autre} et à {}.",
                point.adresse.ip, point.machine.nom
            ));
        }
    }
    Ok(())
}

/// Range une passerelle là où elle sert : l'interface, la sous-interface ou
/// le svi dont le réseau la contient.
fn poser_la_passerelle(machines: &mut [Machine], nom: &str, lieu: &Lieu, ip: Ipv4Addr) {
    let Some(machine) = machines.iter_mut().find(|m| m.nom == nom) else {
        return;
    };
    let passerelle = Some(ip.to_string());
    match lieu {
        Lieu::Interface(_, interface) => {
            if let Some(i) = machine.interfaces.iter_mut().find(|i| &i.nom == interface) {
                i.passerelle = passerelle;
            }
        }
        Lieu::Sous(_, interface, vlan) => {
            if let Some(s) = machine
                .interfaces
                .iter_mut()
                .filter(|i| &i.nom == interface)
                .flat_map(|i| i.sous_interfaces.iter_mut())
                .find(|s| s.vlan == *vlan)
            {
                s.passerelle = passerelle;
            }
        }
        Lieu::Vlan(_, vlan) => {
            if let Some(s) = machine.svi.iter_mut().find(|s| s.vlan == *vlan) {
                s.passerelle = passerelle;
            }
        }
    }
}

/// Les réseaux de niveau 2 du lab : un câble relie ses deux bouts, un switch
/// relie ses ports d'un même VLAN, et un trunk relie le même VLAN des deux
/// côtés. Toutes les adresses d'un réseau doivent y être, et deux réseaux
/// séparés ne partagent pas la même plage.
struct Domaines {
    rang: HashMap<Lieu, usize>,
    parent: Vec<usize>,
    plages: HashMap<usize, Adresse>,
}

impl Domaines {
    fn calculer(machines: &[Machine], cables: &[Cable]) -> Result<Domaines, String> {
        let mut domaines = Domaines {
            rang: HashMap::new(),
            parent: Vec::new(),
            plages: HashMap::new(),
        };
        for cable in cables {
            domaines.relier(machines, cable)?;
        }
        // Pour chaque réseau : sa plage, et la première machine qui l'a donnée.
        let mut premieres: HashMap<usize, &str> = HashMap::new();
        for point in points(machines) {
            let groupe = domaines.groupe(&point.lieu);
            match domaines.plages.get(&groupe) {
                Some(plage) if *plage != point.adresse.reseau() => {
                    return Err(format!(
                        "{} et {} sont dans le même réseau, mais {} n'est pas dans {plage}.",
                        premieres[&groupe], point.machine.nom, point.adresse
                    ));
                }
                Some(_) => {}
                None => {
                    domaines.plages.insert(groupe, point.adresse.reseau());
                    premieres.insert(groupe, &point.machine.nom);
                }
            }
        }
        let mut vues: Vec<Adresse> = Vec::new();
        for plage in domaines.plages.values() {
            if vues.contains(plage) {
                return Err(format!(
                    "Deux réseaux séparés utilisent {plage} : donne une autre plage à l'un des deux. \
                     Deux VLAN différents sont deux réseaux séparés."
                ));
            }
            vues.push(*plage);
        }
        Ok(domaines)
    }

    fn groupe(&mut self, lieu: &Lieu) -> usize {
        let rang = match self.rang.get(lieu) {
            Some(&rang) => rang,
            None => {
                let rang = self.parent.len();
                self.parent.push(rang);
                self.rang.insert(lieu.clone(), rang);
                rang
            }
        };
        let mut i = rang;
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    fn unir(&mut self, a: &Lieu, b: &Lieu) {
        let (a, b) = (self.groupe(a), self.groupe(b));
        self.parent[a] = b;
    }

    fn reseau(&mut self, lieu: &Lieu) -> Option<Adresse> {
        let groupe = self.groupe(lieu);
        self.plages.get(&groupe).copied()
    }

    fn relier(&mut self, machines: &[Machine], cable: &Cable) -> Result<(), String> {
        let trouver = |bout: &Bout| {
            let machine = machines.iter().find(|m| m.nom == bout.machine)?;
            let interface = machine.interfaces.iter().find(|i| i.nom == bout.interface)?;
            Some((machine, interface))
        };
        let (Some((ma, ia)), Some((mb, ib))) = (trouver(&cable.de), trouver(&cable.vers)) else {
            return Ok(());
        };
        match (ma.sorte == Sorte::Switch, mb.sorte == Sorte::Switch) {
            (false, false) => {
                self.unir(
                    &Lieu::Interface(ma.nom.clone(), ia.nom.clone()),
                    &Lieu::Interface(mb.nom.clone(), ib.nom.clone()),
                );
                for (m, i, autre_m, autre_i) in [(ma, ia, mb, ib), (mb, ib, ma, ia)] {
                    for sous in &i.sous_interfaces {
                        if !autre_i.sous_interfaces.iter().any(|s| s.vlan == sous.vlan) {
                            return Err(format!(
                                "La sous-interface {} de {} n'a personne en face : {} n'a pas de \
                                 sous-interface dans le VLAN {}.",
                                sous.nom(Some(&i.nom)),
                                m.nom,
                                autre_m.nom,
                                sous.vlan
                            ));
                        }
                        self.unir(
                            &Lieu::Sous(m.nom.clone(), i.nom.clone(), sous.vlan),
                            &Lieu::Sous(autre_m.nom.clone(), autre_i.nom.clone(), sous.vlan),
                        );
                    }
                }
            }
            (true, true) => {
                let mode = |i: &Interface| match i.vlan {
                    Some(VlanPort::Trunk { .. }) => "trunk",
                    _ => "accès",
                };
                let quoi = format!(
                    "Le câble entre {} {} et {} {}",
                    ma.nom, ia.nom, mb.nom, ib.nom
                );
                if mode(ia) != mode(ib) {
                    return Err(format!(
                        "{quoi} a un trunk d'un côté et un port d'accès de l'autre : règle les deux \
                         bouts pareil."
                    ));
                }
                let (ua, ub) = (
                    VlanPort::sans_etiquette(ia.vlan.as_ref()),
                    VlanPort::sans_etiquette(ib.vlan.as_ref()),
                );
                if ua != ub {
                    return Err(format!(
                        "{quoi} n'a pas le même VLAN des deux côtés ({ua} et {ub})."
                    ));
                }
                let (ta, tb) = (
                    VlanPort::etiquetes(ia.vlan.as_ref()),
                    VlanPort::etiquetes(ib.vlan.as_ref()),
                );
                if ta != tb {
                    return Err(format!(
                        "{quoi} est un trunk qui ne porte pas les mêmes VLAN des deux côtés."
                    ));
                }
                self.unir(
                    &Lieu::Vlan(ma.nom.clone(), ua),
                    &Lieu::Vlan(mb.nom.clone(), ub),
                );
                for &vlan in ta {
                    self.unir(
                        &Lieu::Vlan(ma.nom.clone(), vlan),
                        &Lieu::Vlan(mb.nom.clone(), vlan),
                    );
                }
            }
            _ => {
                let ((m, i), (switch, port)) = if ma.sorte == Sorte::Switch {
                    ((mb, ib), (ma, ia))
                } else {
                    ((ma, ia), (mb, ib))
                };
                self.unir(
                    &Lieu::Interface(m.nom.clone(), i.nom.clone()),
                    &Lieu::Vlan(
                        switch.nom.clone(),
                        VlanPort::sans_etiquette(port.vlan.as_ref()),
                    ),
                );
                let portes = VlanPort::etiquetes(port.vlan.as_ref());
                for sous in &i.sous_interfaces {
                    if !portes.contains(&sous.vlan) {
                        return Err(format!(
                            "La sous-interface {} de {} arrive sur {} de {}, qui ne porte pas le \
                             VLAN {} : fais-en un trunk qui le porte.",
                            sous.nom(Some(&i.nom)),
                            m.nom,
                            port.nom,
                            switch.nom,
                            sous.vlan
                        ));
                    }
                    self.unir(
                        &Lieu::Sous(m.nom.clone(), i.nom.clone(), sous.vlan),
                        &Lieu::Vlan(switch.nom.clone(), sous.vlan),
                    );
                }
            }
        }
        Ok(())
    }

    /// Une passerelle doit être l'adresse d'un routeur, ou d'un switch de
    /// niveau 3, branché dans un réseau de la machine. Rend l'adresse, et
    /// l'endroit de la machine qui y mène.
    fn passerelle_valide(
        &mut self,
        machines: &[Machine],
        nom: &str,
        texte: &str,
        quoi: &str,
    ) -> Result<(Ipv4Addr, Lieu), String> {
        let ip: Ipv4Addr = texte
            .parse()
            .map_err(|_| format!("{quoi} de {nom}, {texte}, n'est pas une adresse IPv4."))?;
        let machine = machines
            .iter()
            .find(|m| m.nom == nom)
            .ok_or_else(|| format!("{nom} n'est pas dans le lab."))?;
        if machine.sorte == Sorte::Switch && machine.svi.is_empty() {
            return Err(format!(
                "Un switch sans svi n'a ni passerelle ni route : retire celles de {nom}."
            ));
        }
        let tous = points(machines);
        let mien = tous
            .iter()
            .find(|p| p.machine.nom == nom && p.adresse.contient(ip))
            .ok_or_else(|| format!("{quoi} de {nom}, {ip}, n'est dans aucun de ses réseaux."))?;
        if mien.adresse.ip == ip {
            return Err(format!("{nom} ne peut pas être sa propre passerelle."));
        }
        let proprietaire = tous
            .iter()
            .find(|p| p.adresse.ip == ip)
            .ok_or_else(|| {
                format!("{quoi} de {nom}, {ip}, n'est l'adresse d'aucune machine du lab.")
            })?;
        let route = proprietaire.machine.sorte == Sorte::Routeur
            || (proprietaire.machine.sorte == Sorte::Switch && !proprietaire.machine.svi.is_empty());
        if !route {
            return Err(format!(
                "{quoi} de {nom} est {}, qui ne route pas : il faut un routeur, ou un switch de \
                 niveau 3 avec des svi.",
                proprietaire.machine.nom
            ));
        }
        let (mien, sien) = (mien.lieu.clone(), proprietaire.lieu.clone());
        let nom_proprietaire = proprietaire.machine.nom.clone();
        if self.groupe(&mien) != self.groupe(&sien) {
            return Err(format!(
                "{quoi} de {nom} est {nom_proprietaire}, qui n'est pas branché dans son réseau."
            ));
        }
        Ok((ip, mien))
    }

    /// Le réseau écrit sur un câble : seulement s'il n'en porte qu'un, sans
    /// VLAN. Dans un lab avec des VLAN, la légende du schéma les dit.
    fn etiquette(&mut self, machines: &[Machine], cable: &Cable, vlans: bool) -> Option<String> {
        let trouver = |bout: &Bout| {
            let machine = machines.iter().find(|m| m.nom == bout.machine)?;
            let interface = machine.interfaces.iter().find(|i| i.nom == bout.interface)?;
            Some((machine, interface))
        };
        let ((ma, ia), (mb, ib)) = (trouver(&cable.de)?, trouver(&cable.vers)?);
        let simple = |i: &Interface| i.vlan.is_none() && i.sous_interfaces.is_empty();
        let switch = ma.sorte == Sorte::Switch || mb.sorte == Sorte::Switch;
        if !simple(ia) || !simple(ib) || (vlans && switch) {
            return None;
        }
        let lieu = if ma.sorte != Sorte::Switch {
            Lieu::Interface(ma.nom.clone(), ia.nom.clone())
        } else if mb.sorte != Sorte::Switch {
            Lieu::Interface(mb.nom.clone(), ib.nom.clone())
        } else {
            Lieu::Vlan(ma.nom.clone(), VLAN_PAR_DEFAUT)
        };
        self.reseau(&lieu).map(|r| r.to_string())
    }

    /// Chaque VLAN du lab et son réseau, pour la légende du schéma.
    fn legende(&mut self, machines: &[Machine]) -> Vec<VlanDuLab> {
        let vlans = vlans_utilises(machines);
        if vlans.is_empty() {
            return Vec::new();
        }
        let switchs: Vec<String> = machines
            .iter()
            .filter(|m| m.sorte == Sorte::Switch)
            .map(|m| m.nom.clone())
            .collect();
        let mut legende = Vec::new();
        for id in vlans.iter().copied().chain(
            (!vlans.contains(&VLAN_PAR_DEFAUT))
                .then_some(VLAN_PAR_DEFAUT),
        ) {
            let reseau = switchs
                .iter()
                .find_map(|s| self.reseau(&Lieu::Vlan(s.clone(), id)));
            // Le VLAN 1 n'entre dans la légende que s'il porte des adresses.
            if id == VLAN_PAR_DEFAUT && !vlans.contains(&id) && reseau.is_none() {
                continue;
            }
            legende.push(VlanDuLab {
                id,
                reseau: reseau.map(|r| r.to_string()),
            });
        }
        legende.sort_by_key(|v| v.id);
        legende
    }
}

fn arrondi(valeur: f64) -> f64 {
    (valeur * 10.0).round() / 10.0
}

/// Les routeurs et les switchs sur une rangée, en suivant leurs câbles ; les
/// autres machines dessous, chacune sous celle du réseau où elle est
/// branchée. Les places sont en pour cent du schéma.
fn placer(machines: &mut [Machine], cables: &[Cable]) {
    let nombre = machines.len();
    let rang: HashMap<String, usize> = machines
        .iter()
        .enumerate()
        .map(|(r, m)| (m.nom.clone(), r))
        .collect();
    let mut voisins: Vec<Vec<usize>> = vec![Vec::new(); nombre];
    for cable in cables {
        let (Some(&a), Some(&b)) = (rang.get(&cable.de.machine), rang.get(&cable.vers.machine))
        else {
            continue;
        };
        if !voisins[a].contains(&b) {
            voisins[a].push(b);
        }
        if !voisins[b].contains(&a) {
            voisins[b].push(a);
        }
    }
    let du_reseau: Vec<bool> = machines
        .iter()
        .map(|m| matches!(m.sorte, Sorte::Routeur | Sorte::Switch))
        .collect();
    let liens_reseau = |r: usize| voisins[r].iter().filter(|&&v| du_reseau[v]).count();

    let mut rangee: Vec<usize> = Vec::new();
    let mut vue = vec![false; nombre];
    for depart in 0..nombre {
        if !du_reseau[depart] || vue[depart] {
            continue;
        }
        // Le groupe de machines du réseau reliées à `depart`, parcouru depuis
        // un bout pour qu'une chaîne reste droite.
        let mut groupe = vec![depart];
        let mut dans_groupe = vec![false; nombre];
        dans_groupe[depart] = true;
        let mut suivant = 0;
        while suivant < groupe.len() {
            for &v in &voisins[groupe[suivant]] {
                if du_reseau[v] && !dans_groupe[v] {
                    dans_groupe[v] = true;
                    groupe.push(v);
                }
            }
            suivant += 1;
        }
        let bout = *groupe
            .iter()
            .min_by_key(|&&r| (liens_reseau(r), r))
            .unwrap_or(&depart);
        let mut pile = vec![bout];
        while let Some(r) = pile.pop() {
            if vue[r] {
                continue;
            }
            vue[r] = true;
            rangee.push(r);
            for &v in voisins[r].iter().rev() {
                if du_reseau[v] && !vue[v] {
                    pile.push(v);
                }
            }
        }
    }

    let mut dessous: Vec<Vec<usize>> = vec![Vec::new(); nombre];
    let mut seules: Vec<usize> = Vec::new();
    for r in 0..nombre {
        if du_reseau[r] {
            continue;
        }
        match voisins[r].iter().find(|&&v| du_reseau[v]) {
            Some(&v) => dessous[v].push(r),
            None => seules.push(r),
        }
    }
    let largeurs: Vec<usize> = rangee.iter().map(|&r| dessous[r].len().max(1)).collect();
    let total = largeurs.iter().sum::<usize>() + seules.len();
    let deux_rangees = !rangee.is_empty() && rangee.len() < nombre;
    let (haut, bas) = if deux_rangees {
        (26.0, 76.0)
    } else {
        (46.0, 46.0)
    };
    let unite = 80.0 / total.max(1) as f64;
    let mut debut = 0.0;
    for (&r, &largeur) in rangee.iter().zip(&largeurs) {
        machines[r].x = arrondi(10.0 + (debut + largeur as f64 / 2.0) * unite);
        machines[r].y = haut;
        for (k, &h) in dessous[r].iter().enumerate() {
            machines[h].x = arrondi(10.0 + (debut + k as f64 + 0.5) * unite);
            machines[h].y = bas;
        }
        debut += largeur as f64;
    }
    for &h in &seules {
        machines[h].x = arrondi(10.0 + (debut + 0.5) * unite);
        machines[h].y = bas;
        debut += 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(nom: &str, sorte: &str, passerelle: Option<&str>) -> MachineProposee {
        MachineProposee {
            nom: nom.into(),
            sorte: sorte.into(),
            passerelle: passerelle.map(str::to_string),
            ..MachineProposee::default()
        }
    }

    fn cable(
        de: &str,
        adresse_de: Option<&str>,
        vers: &str,
        adresse_vers: Option<&str>,
    ) -> CablePropose {
        CablePropose {
            de: BoutPropose {
                machine: de.into(),
                adresse: adresse_de.map(str::to_string),
                ..BoutPropose::default()
            },
            vers: BoutPropose {
                machine: vers.into(),
                adresse: adresse_vers.map(str::to_string),
                ..BoutPropose::default()
            },
        }
    }

    /// Deux réseaux, chacun derrière son switch, et un routeur entre les deux.
    fn deux_reseaux() -> Proposition {
        Proposition {
            nom: "Deux réseaux".into(),
            machines: vec![
                machine("r1", "routeur", None),
                machine("sw1", "switch", None),
                machine("sw2", "switch", None),
                machine("pc1", "poste", Some("10.0.1.1")),
                machine("pc2", "poste", Some("10.0.1.1")),
                machine("srv1", "serveur", Some("10.0.2.1")),
            ],
            cables: vec![
                cable("r1", Some("10.0.1.1/24"), "sw1", None),
                cable("r1", Some("10.0.2.1/24"), "sw2", None),
                cable("pc1", Some("10.0.1.10/24"), "sw1", None),
                cable("pc2", Some("10.0.1.11/24"), "sw1", None),
                cable("srv1", Some("10.0.2.10/24"), "sw2", None),
            ],
        }
    }

    #[test]
    fn un_lab_propose_se_relit_comme_l_ia_l_ecrit() {
        let lab = construire(&deux_reseaux()).unwrap();
        let relu = en_proposition(&lab);
        assert_eq!(construire(&relu).unwrap(), lab);
        let pc1 = relu.machines.iter().find(|m| m.nom == "pc1").unwrap();
        assert_eq!(pc1.sorte, "poste");
        assert_eq!(pc1.passerelle.as_deref(), Some("10.0.1.1"));
        assert_eq!(relu.cables[0].de.adresse.as_deref(), Some("10.0.1.1/24"));
        assert_eq!(relu.cables[0].vers.adresse, None);
    }

    #[test]
    fn une_machine_retiree_ne_revient_pas_dans_ce_que_lit_l_ia() {
        let lab = retirer(&construire(&deux_reseaux()).unwrap(), "pc2");
        let relu = en_proposition(&lab);
        assert!(relu.machines.iter().all(|m| m.nom != "pc2"));
        assert!(
            relu.cables
                .iter()
                .all(|c| c.de.machine != "pc2" && c.vers.machine != "pc2")
        );
        let refait = construire(&relu).unwrap();
        assert_eq!(refait.machines.len(), 5);
    }

    #[test]
    fn construit_un_lab_avec_ses_interfaces_et_ses_reseaux() {
        let lab = construire(&deux_reseaux()).unwrap();
        let r1 = &lab.machines[0];
        assert!(r1.transfere);
        assert_eq!(r1.interfaces.len(), 2);
        assert_eq!(r1.interfaces[1].nom, "eth1");
        assert_eq!(r1.interfaces[1].adresse.as_deref(), Some("10.0.2.1/24"));
        let sw1 = &lab.machines[1];
        assert_eq!(sw1.interfaces.len(), 3);
        assert!(sw1.interfaces.iter().all(|i| i.adresse.is_none()));
        let pc1 = lab.machines.iter().find(|m| m.nom == "pc1").unwrap();
        assert_eq!(pc1.interfaces[0].passerelle.as_deref(), Some("10.0.1.1"));
        assert!(!pc1.transfere);
        assert_eq!(lab.cables[2].de.interface, "eth0");
        assert_eq!(lab.cables[2].vers.interface, "swp1");
        assert_eq!(lab.cables[0].vers.interface, "swp25");
        assert_eq!(sw1.ports, Some(24));
        assert!(lab.vlans.is_empty());
        assert_eq!(lab.cables[2].reseau.as_deref(), Some("10.0.1.0/24"));
        assert_eq!(lab.cables[1].reseau.as_deref(), Some("10.0.2.0/24"));
    }

    #[test]
    fn place_le_reseau_en_haut_et_les_postes_dessous() {
        let lab = construire(&deux_reseaux()).unwrap();
        let place = |nom: &str| {
            let m = lab.machines.iter().find(|m| m.nom == nom).unwrap();
            (m.x, m.y)
        };
        let (sw1, r1, sw2) = (place("sw1"), place("r1"), place("sw2"));
        assert!(sw1.0 < r1.0 && r1.0 < sw2.0, "{sw1:?} {r1:?} {sw2:?}");
        assert_eq!((sw1.1, r1.1, sw2.1), (26.0, 26.0, 26.0));
        let (pc1, pc2, srv1) = (place("pc1"), place("pc2"), place("srv1"));
        assert_eq!((pc1.1, pc2.1, srv1.1), (76.0, 76.0, 76.0));
        assert!(pc1.0 < sw1.0 && sw1.0 < pc2.0);
        assert_eq!(srv1.0, sw2.0);
        for (x, _) in [sw1, r1, sw2, pc1, pc2, srv1] {
            assert!((10.0..=90.0).contains(&x));
        }
    }

    #[test]
    fn un_routeur_et_deux_postes_ressemblent_au_premier_lab() {
        let proposition = Proposition {
            nom: "Deux postes".into(),
            machines: vec![
                machine("pc1", "poste", Some("10.0.1.1")),
                machine("routeur", "routeur", None),
                machine("pc2", "poste", Some("10.0.2.1")),
            ],
            cables: vec![
                cable("pc1", Some("10.0.1.10/24"), "routeur", Some("10.0.1.1/24")),
                cable("routeur", Some("10.0.2.1/24"), "pc2", Some("10.0.2.10/24")),
            ],
        };
        let lab = construire(&proposition).unwrap();
        let xy: Vec<(f64, f64)> = lab.machines.iter().map(|m| (m.x, m.y)).collect();
        assert_eq!(xy, vec![(30.0, 76.0), (50.0, 26.0), (70.0, 76.0)]);
    }

    #[test]
    fn des_postes_seuls_tiennent_sur_une_rangee() {
        let proposition = Proposition {
            nom: "Deux postes reliés".into(),
            machines: vec![machine("a", "poste", None), machine("b", "poste", None)],
            cables: vec![cable("a", Some("10.0.0.1/30"), "b", Some("10.0.0.2/30"))],
        };
        let lab = construire(&proposition).unwrap();
        assert_eq!(
            lab.machines.iter().map(|m| (m.x, m.y)).collect::<Vec<_>>(),
            vec![(30.0, 46.0), (70.0, 46.0)]
        );
    }

    #[test]
    fn une_chaine_de_routeurs_reste_dans_l_ordre() {
        let mut proposition = Proposition {
            nom: "Trois routeurs".into(),
            machines: vec![
                machine("r2", "routeur", None),
                machine("r1", "routeur", None),
                machine("r3", "routeur", None),
            ],
            cables: vec![
                cable("r1", Some("10.0.12.1/24"), "r2", Some("10.0.12.2/24")),
                cable("r2", Some("10.0.23.2/24"), "r3", Some("10.0.23.3/24")),
            ],
        };
        proposition.machines[1].routes = vec![Route {
            destination: "10.0.23.0/24".into(),
            passerelle: "10.0.12.2".into(),
        }];
        let lab = construire(&proposition).unwrap();
        let x = |nom: &str| lab.machines.iter().find(|m| m.nom == nom).unwrap().x;
        assert!(x("r1") < x("r2") && x("r2") < x("r3"));
        let r1 = lab.machines.iter().find(|m| m.nom == "r1").unwrap();
        assert_eq!(r1.routes[0].destination, "10.0.23.0/24");
    }

    fn refus(proposition: &Proposition) -> String {
        construire(proposition).unwrap_err()
    }

    #[test]
    fn refuse_ce_qui_ne_tournerait_pas() {
        let mut p = deux_reseaux();
        p.machines[4].nom = "pc1".into();
        assert!(refus(&p).contains("Deux machines s'appellent pc1"));

        let mut p = deux_reseaux();
        p.machines[3].nom = "PC_1".into();
        assert!(refus(&p).contains("ne peut pas nommer une machine"));

        let mut p = deux_reseaux();
        p.machines[1].sorte = "pare-feu".into();
        assert!(refus(&p).contains("les pare-feu n'existent pas encore"));

        let mut p = deux_reseaux();
        p.cables[0].vers.adresse = Some("10.0.1.2/24".into());
        assert!(refus(&p).contains("Un port de switch n'a pas d'adresse"));

        let mut p = deux_reseaux();
        p.cables[3].de.adresse = Some("10.0.9.11/24".into());
        assert!(refus(&p).contains("sont dans le même réseau"));

        let mut p = deux_reseaux();
        p.cables[3].de.adresse = Some("10.0.1.10/24".into());
        assert!(refus(&p).contains("est donnée deux fois"));

        let mut p = deux_reseaux();
        p.cables[3].de.adresse = Some("10.0.1.255/24".into());
        assert!(refus(&p).contains("diffusion"));

        let mut p = deux_reseaux();
        p.machines[3].passerelle = Some("10.0.1.11".into());
        assert!(refus(&p).contains("qui ne route pas"));

        let mut p = deux_reseaux();
        p.machines[3].passerelle = Some("10.0.2.1".into());
        assert!(refus(&p).contains("n'est dans aucun de ses réseaux"));

        let mut p = deux_reseaux();
        p.machines[3].passerelle = Some("10.0.1.254".into());
        assert!(refus(&p).contains("n'est l'adresse d'aucune machine"));

        let mut p = deux_reseaux();
        p.machines[3].routes = vec![Route {
            destination: "10.0.2.5/24".into(),
            passerelle: "10.0.1.1".into(),
        }];
        assert!(refus(&p).contains("doit être un réseau : 10.0.2.0/24"));

        let mut p = deux_reseaux();
        p.cables.push(cable("pc1", None, "pc1", None));
        assert!(refus(&p).contains("à elle-même"));

        let mut p = deux_reseaux();
        p.cables.push(cable("pc1", None, "pc9", None));
        assert!(refus(&p).contains("pc9, qui n'est pas dans le lab"));

        let mut p = deux_reseaux();
        p.machines = (0..13)
            .map(|n| machine(&format!("pc{n}"), "poste", None))
            .collect();
        p.cables.clear();
        assert!(refus(&p).contains("13 machines, c'est trop"));
    }

    #[test]
    fn deux_reseaux_separes_ne_partagent_pas_une_plage() {
        let proposition = Proposition {
            nom: "Doublon".into(),
            machines: vec![
                machine("a", "poste", None),
                machine("b", "poste", None),
                machine("c", "poste", None),
                machine("d", "poste", None),
            ],
            cables: vec![
                cable("a", Some("10.0.0.1/24"), "b", Some("10.0.0.2/24")),
                cable("c", Some("10.0.0.3/24"), "d", Some("10.0.0.4/24")),
            ],
        };
        assert!(refus(&proposition).contains("Deux réseaux séparés utilisent 10.0.0.0/24"));
    }

    #[test]
    fn retirer_une_machine_emporte_ses_cables_et_ses_passerelles() {
        let lab = construire(&deux_reseaux()).unwrap();
        let sans_pc2 = retirer(&lab, "pc2");
        assert_eq!(sans_pc2.machines.len(), 5);
        assert_eq!(sans_pc2.cables.len(), 4);
        let sw1 = sans_pc2.machines.iter().find(|m| m.nom == "sw1").unwrap();
        assert_eq!(sw1.interfaces.len(), 2);

        let sans_r1 = retirer(&lab, "r1");
        let pc1 = sans_r1.machines.iter().find(|m| m.nom == "pc1").unwrap();
        assert_eq!(pc1.interfaces[0].passerelle, None);
        assert!(
            sans_r1
                .cables
                .iter()
                .all(|c| c.de.machine != "r1" && c.vers.machine != "r1")
        );
    }

    #[test]
    fn se_lit_comme_l_ia_l_ecrit() {
        let texte = r#"{
            "nom": "Un switch et deux postes",
            "machines": [
                {"nom": "sw1", "sorte": "switch"},
                {"nom": "pc1", "sorte": "poste"},
                {"nom": "pc2", "sorte": "poste"}
            ],
            "cables": [
                {"de": {"machine": "pc1", "adresse": "192.168.1.10/24"}, "vers": {"machine": "sw1"}},
                {"de": {"machine": "pc2", "adresse": "192.168.1.11/24"}, "vers": {"machine": "sw1"}}
            ]
        }"#;
        let proposition: Proposition = serde_json::from_str(texte).unwrap();
        let lab = construire(&proposition).unwrap();
        assert_eq!(lab.cables[0].reseau.as_deref(), Some("192.168.1.0/24"));
        assert_eq!(lab.machines[0].x, 50.0);
    }

    fn bout(machine: &str) -> BoutPropose {
        BoutPropose {
            machine: machine.into(),
            ..BoutPropose::default()
        }
    }

    fn poste(machine: &str, adresse: &str) -> BoutPropose {
        BoutPropose {
            adresse: Some(adresse.into()),
            ..bout(machine)
        }
    }

    fn acces(switch: &str, vlan: u16) -> BoutPropose {
        BoutPropose {
            vlan: Some(vlan),
            ..bout(switch)
        }
    }

    fn trunk(switch: &str, vlans: &[u16]) -> BoutPropose {
        BoutPropose {
            vlans: vlans.to_vec(),
            ..bout(switch)
        }
    }

    fn dans(vlan: u16, adresse: &str) -> SurVlan {
        SurVlan {
            vlan,
            adresse: adresse.into(),
            passerelle: None,
        }
    }

    fn relie(de: BoutPropose, vers: BoutPropose) -> CablePropose {
        CablePropose { de, vers }
    }

    /// Le lab de la maquette : un routeur sur un trunk, deux switchs reliés
    /// deux fois, et deux VLAN qui passent par les deux.
    fn deux_vlan() -> Proposition {
        Proposition {
            nom: "Deux VLAN et deux switchs".into(),
            machines: vec![
                machine("r1", "routeur", None),
                MachineProposee {
                    priorite: Some(4096),
                    ..machine("sw1", "switch", None)
                },
                machine("sw2", "switch", None),
                machine("pc1", "poste", Some("10.0.10.1")),
                machine("pc2", "poste", Some("10.0.20.1")),
                machine("pc3", "poste", Some("10.0.10.1")),
                machine("srv1", "serveur", Some("10.0.20.1")),
            ],
            cables: vec![
                relie(
                    BoutPropose {
                        sous_interfaces: vec![dans(10, "10.0.10.1/24"), dans(20, "10.0.20.1/24")],
                        ..bout("r1")
                    },
                    trunk("sw1", &[10, 20]),
                ),
                relie(trunk("sw1", &[20, 10]), trunk("sw2", &[10, 20])),
                relie(trunk("sw1", &[10, 20]), trunk("sw2", &[10, 20])),
                relie(poste("pc1", "10.0.10.10/24"), acces("sw1", 10)),
                relie(poste("pc2", "10.0.20.10/24"), acces("sw1", 20)),
                relie(poste("pc3", "10.0.10.11/24"), acces("sw2", 10)),
                relie(poste("srv1", "10.0.20.20/24"), acces("sw2", 20)),
            ],
        }
    }

    /// Un switch de niveau 3 qui route lui-même entre ses VLAN.
    fn switch_de_niveau_3() -> Proposition {
        Proposition {
            nom: "Un switch de niveau 3".into(),
            machines: vec![
                MachineProposee {
                    ports: Some(8),
                    svi: vec![dans(10, "10.0.10.1/24"), dans(20, "10.0.20.1/24")],
                    ..machine("sw1", "switch", None)
                },
                machine("pc1", "poste", Some("10.0.10.1")),
                machine("srv1", "serveur", Some("10.0.20.1")),
            ],
            cables: vec![
                relie(poste("pc1", "10.0.10.10/24"), acces("sw1", 10)),
                relie(poste("srv1", "10.0.20.10/24"), acces("sw1", 20)),
            ],
        }
    }

    fn trouver<'a>(lab: &'a Lab, nom: &str) -> &'a Machine {
        lab.machines.iter().find(|m| m.nom == nom).unwrap()
    }

    #[test]
    fn un_routeur_sur_un_trunk_route_entre_deux_vlan() {
        let lab = construire(&deux_vlan()).unwrap();
        let r1 = trouver(&lab, "r1");
        assert!(r1.transfere);
        assert_eq!(r1.interfaces[0].adresse, None);
        let sous: Vec<String> = r1.interfaces[0]
            .sous_interfaces
            .iter()
            .map(|s| s.nom(Some("eth0")))
            .collect();
        assert_eq!(sous, ["eth0.10", "eth0.20"]);

        let sw1 = trouver(&lab, "sw1");
        assert!(!sw1.transfere);
        assert_eq!(sw1.priorite_stp, Some(4096));
        let ports: Vec<&str> = sw1.interfaces.iter().map(|i| i.nom.as_str()).collect();
        assert_eq!(ports, ["swp25", "swp26", "swp27", "swp1", "swp2"]);
        let trunk = Some(VlanPort::Trunk { vlans: vec![10, 20] });
        assert_eq!(sw1.interfaces[0].vlan, trunk);
        assert_eq!(sw1.interfaces[1].vlan, trunk);
        assert_eq!(sw1.interfaces[3].vlan, Some(VlanPort::Acces { vlan: 10 }));

        let pc1 = trouver(&lab, "pc1");
        assert_eq!(pc1.interfaces[0].passerelle.as_deref(), Some("10.0.10.1"));
        assert!(lab.cables.iter().all(|c| c.reseau.is_none()));
        assert_eq!(
            lab.vlans,
            vec![
                VlanDuLab {
                    id: 10,
                    reseau: Some("10.0.10.0/24".into())
                },
                VlanDuLab {
                    id: 20,
                    reseau: Some("10.0.20.0/24".into())
                },
            ]
        );
        assert!(lab.a_des_vlan());
        assert_eq!(construire(&en_proposition(&lab)).unwrap(), lab);
    }

    #[test]
    fn un_switch_de_niveau_3_route_lui_meme() {
        let lab = construire(&switch_de_niveau_3()).unwrap();
        let sw1 = trouver(&lab, "sw1");
        assert!(sw1.transfere);
        assert_eq!(sw1.ports, Some(8));
        assert_eq!(sw1.ports_sfp(), 0);
        let srv1 = trouver(&lab, "srv1");
        assert_eq!(srv1.interfaces[0].passerelle.as_deref(), Some("10.0.20.1"));
        assert_eq!(lab.vlans.len(), 2);
        assert_eq!(construire(&en_proposition(&lab)).unwrap(), lab);
    }

    #[test]
    fn le_vlan_1_seul_n_est_pas_un_lab_a_vlan() {
        let mut p = deux_reseaux();
        p.cables[2].vers.vlan = Some(1);
        let lab = construire(&p).unwrap();
        assert!(!lab.a_des_vlan());
        assert!(lab.vlans.is_empty());
        assert_eq!(lab.cables[2].reseau.as_deref(), Some("10.0.1.0/24"));
    }

    #[test]
    fn les_ports_se_choisissent_comme_sur_un_vrai_switch() {
        let mut p = deux_vlan();
        p.cables[3].vers.port = Some(24);
        p.cables[4].vers.port = Some(1);
        let lab = construire(&p).unwrap();
        let ports: Vec<&str> = trouver(&lab, "sw1")
            .interfaces
            .iter()
            .map(|i| i.nom.as_str())
            .collect();
        assert_eq!(ports, ["swp25", "swp26", "swp27", "swp24", "swp1"]);
        let relu = en_proposition(&lab);
        assert_eq!(relu.cables[3].vers.port, Some(24));
        assert_eq!(relu.cables[3].vers.vlan, Some(10));
        assert_eq!(relu.cables[1].de.vlans, [10, 20]);
    }

    #[test]
    fn refuse_des_vlan_qui_ne_tourneraient_pas() {
        let refuse = |changer: &dyn Fn(&mut Proposition), attendu: &str| {
            let mut p = deux_vlan();
            changer(&mut p);
            let dit = refus(&p);
            assert!(dit.contains(attendu), "{dit}");
        };
        refuse(
            &|p| p.cables[1].vers = acces("sw2", 10),
            "a un trunk d'un côté et un port d'accès de l'autre",
        );
        refuse(
            &|p| {
                p.cables[1].de = acces("sw1", 10);
                p.cables[1].vers = acces("sw2", 20);
            },
            "n'a pas le même VLAN des deux côtés (10 et 20)",
        );
        refuse(
            &|p| p.cables[1].vers = trunk("sw2", &[10]),
            "ne porte pas les mêmes VLAN des deux côtés",
        );
        refuse(
            &|p| p.cables[0].vers = trunk("sw1", &[10]),
            "ne porte pas le VLAN 20",
        );
        refuse(
            &|p| p.cables[3].de.port = Some(1),
            "se donnent du côté du switch",
        );
        refuse(
            &|p| p.cables[3].vers.vlan = Some(4095),
            "le VLAN 4095 n'existe pas",
        );
        refuse(
            &|p| p.cables[0].vers = trunk("sw1", &[1, 10, 20]),
            "Le VLAN 1 passe déjà sans étiquette",
        );
        refuse(
            &|p| p.cables[3].vers.vlans = vec![10],
            "soit en accès (vlan), soit en trunk (vlans)",
        );
        refuse(
            &|p| p.cables[3].vers.port = Some(29),
            "n'a pas de port swp29 : ses ports vont de swp1 à swp28",
        );
        refuse(
            &|p| {
                p.cables[3].vers.port = Some(2);
                p.cables[4].vers.port = Some(2);
            },
            "swp2 de sw1 a déjà un câble",
        );
        refuse(
            &|p| p.machines[2].ports = Some(16),
            "un switch a 8, 24 ou 48 ports en cuivre, pas 16",
        );
        refuse(
            &|p| p.machines[1].priorite = Some(1000),
            "se règle par pas de 4096",
        );
        refuse(
            &|p| p.machines[0].svi = vec![dans(30, "10.0.30.1/24")],
            "r1 n'est pas un switch",
        );
        refuse(
            &|p| p.machines[2].passerelle = Some("10.0.10.1".into()),
            "Un switch sans svi n'a ni passerelle ni route",
        );
        refuse(
            &|p| p.machines[3].passerelle = Some("10.0.20.1".into()),
            "n'est dans aucun de ses réseaux",
        );
        refuse(
            &|p| p.cables[0].de.sous_interfaces.push(dans(10, "10.0.10.2/24")),
            "a deux sous-interfaces eth0.10",
        );
    }

    #[test]
    fn deux_vlan_sont_deux_reseaux_separes() {
        let mut p = switch_de_niveau_3();
        p.machines.push(machine("pc2", "poste", None));
        p.cables.push(relie(poste("pc2", "10.0.10.12/24"), acces("sw1", 30)));
        let dit = refus(&p);
        assert!(dit.contains("Deux réseaux séparés utilisent 10.0.10.0/24"), "{dit}");
        assert!(dit.contains("Deux VLAN différents"), "{dit}");

        let mut p = switch_de_niveau_3();
        p.machines[0].svi.push(dans(10, "10.0.10.2/24"));
        assert!(refus(&p).contains("a deux interfaces dans le VLAN 10"));
    }

    #[test]
    fn une_sous_interface_attend_la_meme_en_face() {
        let p = Proposition {
            nom: "Deux routeurs".into(),
            machines: vec![machine("r1", "routeur", None), machine("r2", "routeur", None)],
            cables: vec![relie(
                BoutPropose {
                    sous_interfaces: vec![dans(10, "10.0.10.1/30")],
                    ..bout("r1")
                },
                bout("r2"),
            )],
        };
        assert!(refus(&p).contains("n'a personne en face"));
    }

    #[test]
    fn retirer_un_routeur_garde_les_vlan_et_leur_legende() {
        let lab = construire(&deux_vlan()).unwrap();
        let sans_r1 = retirer(&lab, "r1");
        assert!(trouver(&sans_r1, "pc1").interfaces[0].passerelle.is_none());
        assert_eq!(trouver(&sans_r1, "sw1").interfaces.len(), 4);
        assert_eq!(sans_r1.vlans, lab.vlans);
        assert_eq!(construire(&en_proposition(&sans_r1)).unwrap(), sans_r1);

        let sans_sw1 = retirer(&lab, "sw1");
        assert!(trouver(&sans_sw1, "r1").interfaces.is_empty());
        assert_eq!(sans_sw1.vlans.len(), 2);
    }

    #[test]
    fn des_vlan_se_lisent_comme_l_ia_les_ecrit() {
        let texte = r#"{
            "nom": "Un switch de niveau 3",
            "machines": [
                {"nom": "sw1", "sorte": "switch", "ports": 8, "priorite": 4096,
                 "svi": [{"vlan": 10, "adresse": "10.0.10.1/24"}]},
                {"nom": "r1", "sorte": "routeur"},
                {"nom": "pc1", "sorte": "poste", "passerelle": "10.0.10.1"}
            ],
            "cables": [
                {"de": {"machine": "pc1", "adresse": "10.0.10.10/24"},
                 "vers": {"machine": "sw1", "port": 3, "vlan": 10}},
                {"de": {"machine": "r1", "sousInterfaces": [{"vlan": 10, "adresse": "10.0.10.254/24"}]},
                 "vers": {"machine": "sw1", "vlans": [10]}}
            ]
        }"#;
        let proposition: Proposition = serde_json::from_str(texte).unwrap();
        let lab = construire(&proposition).unwrap();
        assert_eq!(lab.cables[0].vers.interface, "swp3");
        assert_eq!(lab.cables[1].vers.interface, "swp1");
        let r1 = trouver(&lab, "r1");
        assert_eq!(r1.interfaces[0].sous_interfaces[0].vlan, 10);
    }
}
