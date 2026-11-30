//! Ce que les switchs qui tournent disent de leurs ports : l'état STP et les
//! VLAN, lus dans chaque switch avec `ip` et `bridge`. C'est ce que montrent
//! `show spanning-tree` et `show vlan` sur un switch Cisco.

use serde::{Deserialize, Serialize};

use crate::lab::{self, Bout, Lab, Machine, Marche, PONT, Sorte, TypeDePort, VlanPort};

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EtatStp {
    Transmet,
    Bloque,
    Ecoute,
    Apprend,
    Desactive,
}

impl EtatStp {
    fn lire(etat: &str) -> Option<EtatStp> {
        match etat {
            "forwarding" => Some(EtatStp::Transmet),
            "blocking" => Some(EtatStp::Bloque),
            "listening" => Some(EtatStp::Ecoute),
            "learning" => Some(EtatStp::Apprend),
            "disabled" => Some(EtatStp::Desactive),
            _ => None,
        }
    }
}

/// Les VLAN d'un port, tels que le switch les applique.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct VlansDuPort {
    /// Le VLAN des trames qui arrivent sans étiquette (le PVID).
    pub natif: Option<u16>,
    /// Les VLAN qui passent avec leur étiquette.
    pub etiquetes: Vec<u16>,
}

impl VlansDuPort {
    fn prevus(vlan: Option<&VlanPort>) -> VlansDuPort {
        VlansDuPort {
            natif: Some(VlanPort::sans_etiquette(vlan)),
            etiquetes: VlanPort::etiquetes(vlan).to_vec(),
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PortDuSwitch {
    pub nom: String,
    pub sfp: bool,
    /// La machine et l'interface au bout du câble.
    pub en_face: Option<Bout>,
    /// Rien quand le pont ne filtre pas les VLAN : tout passe.
    pub vlans: Option<VlansDuPort>,
    /// Rien quand le switch est arrêté.
    pub stp: Option<EtatStp>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FicheSwitch {
    pub nom: String,
    pub cuivre: u16,
    pub sfp: u16,
    pub en_marche: bool,
    /// STP tourne sur le pont.
    pub stp: bool,
    /// Le pont filtre les VLAN.
    pub filtrage: bool,
    /// Le switch racine de STP, quand il est du lab.
    pub racine: Option<String>,
    /// Les ports qui ont un câble, dans l'ordre de leur numéro.
    pub ports: Vec<PortDuSwitch>,
}

#[derive(Default)]
struct InfoDuPont {
    stp_state: u8,
    vlan_filtering: u8,
    bridge_id: Option<String>,
    root_id: Option<String>,
}

#[derive(Deserialize)]
struct PortLu {
    ifname: String,
    master: Option<String>,
    state: Option<String>,
}

#[derive(Deserialize)]
struct VlansLus {
    ifname: String,
    #[serde(default)]
    vlans: Vec<VlanLu>,
}

#[derive(Deserialize)]
struct VlanLu {
    vlan: u16,
    #[serde(rename = "vlanEnd")]
    vlan_fin: Option<u16>,
    #[serde(default)]
    flags: Vec<String>,
}

/// Ce qu'un switch qui tourne répond, ligne à ligne : son pont, ses ports,
/// leurs VLAN. Une commande qui échoue écrit null : le pont a pu être retiré
/// par une panne. La racine se lit dans /sys : iproute2 6.1 affiche
/// l'identifiant du pont à sa place (corrigé en 6.15, mesuré).
const LECTURE: &str = "p=/sys/class/net/br0/bridge; if [ -d $p ]; then \
                       echo $(cat $p/stp_state) $(cat $p/vlan_filtering 2>/dev/null || echo 0) \
                       $(cat $p/bridge_id) $(cat $p/root_id); else echo null; fi; \
                       bridge -j link show 2>/dev/null || echo null; \
                       bridge -j vlan show 2>/dev/null || echo null";

/// Ce qu'un switch a dit de lui-même.
#[derive(Default)]
struct Lu {
    pont: InfoDuPont,
    ports: Vec<PortLu>,
    vlans: Vec<VlansLus>,
}

fn lire_le_pont(ligne: &str) -> InfoDuPont {
    let mots: Vec<&str> = ligne.split_whitespace().collect();
    match mots[..] {
        [stp, filtrage, pont, racine] => InfoDuPont {
            stp_state: stp.parse().unwrap_or(0),
            vlan_filtering: filtrage.parse().unwrap_or(0),
            bridge_id: Some(pont.to_string()),
            root_id: Some(racine.to_string()),
        },
        _ => InfoDuPont::default(),
    }
}

fn lire(sortie: &str) -> Lu {
    let mut lignes = sortie.lines().map(str::trim);
    let pont = lignes.next().map(lire_le_pont).unwrap_or_default();
    let ports = lignes
        .next()
        .and_then(|l| serde_json::from_str::<Vec<PortLu>>(l).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.master.as_deref() == Some(PONT))
        .collect();
    let vlans = lignes
        .next()
        .and_then(|l| serde_json::from_str(l).ok())
        .unwrap_or_default();
    Lu { pont, ports, vlans }
}

fn vlans_lus(lu: &Lu, port: &str) -> VlansDuPort {
    let mut vus = VlansDuPort::default();
    for vlan in lu
        .vlans
        .iter()
        .filter(|v| v.ifname == port)
        .flat_map(|v| &v.vlans)
    {
        for id in vlan.vlan..=vlan.vlan_fin.unwrap_or(vlan.vlan) {
            if vlan.flags.iter().any(|f| f == "PVID") {
                vus.natif = Some(id);
            } else {
                vus.etiquetes.push(id);
            }
        }
    }
    vus
}

fn en_face(lab: &Lab, switch: &str, port: &str) -> Option<Bout> {
    lab.cables.iter().find_map(|c| {
        if c.de.machine == switch && c.de.interface == port {
            Some(c.vers.clone())
        } else if c.vers.machine == switch && c.vers.interface == port {
            Some(c.de.clone())
        } else {
            None
        }
    })
}

fn fiche(lab: &Lab, switch: &Machine, lu: Option<&Lu>, racine: Option<String>) -> FicheSwitch {
    let filtrage = lu.map_or(lab.a_des_vlan(), |lu| lu.pont.vlan_filtering != 0);
    let mut ports: Vec<PortDuSwitch> = switch
        .interfaces
        .iter()
        .map(|interface| {
            let numero = lab::numero_de_port(&interface.nom).unwrap_or(0);
            let vlans = match lu {
                Some(lu) => filtrage.then(|| vlans_lus(lu, &interface.nom)),
                None => filtrage.then(|| VlansDuPort::prevus(interface.vlan.as_ref())),
            };
            PortDuSwitch {
                nom: interface.nom.clone(),
                sfp: switch.type_de_port(numero) == Some(TypeDePort::Sfp),
                en_face: en_face(lab, &switch.nom, &interface.nom),
                vlans,
                stp: lu.and_then(|lu| {
                    lu.ports
                        .iter()
                        .find(|p| p.ifname == interface.nom)
                        .and_then(|p| p.state.as_deref())
                        .and_then(EtatStp::lire)
                }),
            }
        })
        .collect();
    ports.sort_by_key(|p| lab::numero_de_port(&p.nom));
    FicheSwitch {
        nom: switch.nom.clone(),
        cuivre: switch.ports_cuivre(),
        sfp: switch.ports_sfp(),
        en_marche: lu.is_some(),
        stp: lu.is_some_and(|lu| lu.pont.stp_state != 0),
        filtrage,
        racine,
        ports,
    }
}

/// La fiche de chaque switch du lab : lue dans ceux qui tournent, prévue
/// pour les autres.
pub fn fiches(lab: &Lab) -> Result<Vec<FicheSwitch>, String> {
    let switchs: Vec<&Machine> = lab
        .machines
        .iter()
        .filter(|m| m.sorte == Sorte::Switch)
        .collect();
    if switchs.is_empty() {
        return Ok(Vec::new());
    }
    let etat = lab::etat(lab)?;
    let tourne = |nom: &str| {
        etat.machines
            .iter()
            .any(|m| m.nom == nom && m.marche == Marche::EnMarche)
    };
    let lus: Vec<Option<Lu>> = switchs
        .iter()
        .map(|switch| {
            tourne(&switch.nom)
                .then(|| lab::commande_dans(lab, &switch.nom, LECTURE, 5).ok())
                .flatten()
                .filter(|(code, _)| *code == Some(0))
                .map(|(_, sortie)| lire(&sortie))
        })
        .collect();
    Ok(assembler(lab, &switchs, &lus))
}

fn assembler(lab: &Lab, switchs: &[&Machine], lus: &[Option<Lu>]) -> Vec<FicheSwitch> {
    let nom_du_pont = |id: &str| {
        switchs.iter().zip(lus).find_map(|(switch, lu)| {
            lu.as_ref()
                .filter(|lu| lu.pont.bridge_id.as_deref() == Some(id))
                .map(|_| switch.nom.clone())
        })
    };
    switchs
        .iter()
        .zip(lus)
        .map(|(switch, lu)| {
            let racine = lu
                .as_ref()
                .filter(|lu| lu.pont.stp_state != 0)
                .and_then(|lu| lu.pont.root_id.as_deref())
                .and_then(nom_du_pont);
            fiche(lab, switch, lu.as_ref(), racine)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proposition::{self, BoutPropose, CablePropose, MachineProposee, Proposition};

    fn lab() -> Lab {
        let machine = |nom: &str, sorte: &str| MachineProposee {
            nom: nom.into(),
            sorte: sorte.into(),
            ..MachineProposee::default()
        };
        let bout = |machine: &str| BoutPropose {
            machine: machine.into(),
            ..BoutPropose::default()
        };
        proposition::construire(&Proposition {
            nom: "Deux switchs".into(),
            machines: vec![machine("sw1", "switch"), machine("sw2", "switch")],
            cables: vec![
                CablePropose {
                    de: bout("sw1"),
                    vers: bout("sw2"),
                },
                CablePropose {
                    de: bout("sw1"),
                    vers: bout("sw2"),
                },
            ],
        })
        .unwrap()
    }

    /// Relevé sur un vrai switch du lab, STP en marche, le 23 novembre 2026.
    fn sortie(bridge_id: &str, root_id: &str, deuxieme: &str) -> String {
        format!(
            r#"1 0 {bridge_id} {root_id}
[{{"ifindex":5,"link":"if6","ifname":"swp25","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"mtu":1500,"master":"br0","state":"forwarding","priority":32,"cost":2}},{{"ifindex":7,"link":"if8","ifname":"swp26","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"mtu":1500,"master":"br0","state":"{deuxieme}","priority":32,"cost":2}}]
[]"#
        )
    }

    #[test]
    fn lit_l_etat_stp_et_trouve_la_racine() {
        let lab = lab();
        let switchs: Vec<&Machine> = lab.machines.iter().collect();
        let racine = "1000.66d56c1f1b9e";
        let lus = [
            Some(lire(&sortie(racine, racine, "forwarding"))),
            Some(lire(&sortie("8000.9279455275c3", racine, "blocking"))),
        ];
        let fiches = assembler(&lab, &switchs, &lus);
        assert_eq!(fiches[1].racine.as_deref(), Some("sw1"));
        assert_eq!(fiches[0].racine.as_deref(), Some("sw1"));
        let sw2 = &fiches[1];
        assert!(sw2.en_marche && sw2.stp && !sw2.filtrage);
        assert_eq!((sw2.cuivre, sw2.sfp), (24, 4));
        assert_eq!(sw2.ports[1].nom, "swp26");
        assert!(sw2.ports[1].sfp);
        assert_eq!(sw2.ports[1].stp, Some(EtatStp::Bloque));
        assert_eq!(sw2.ports[0].stp, Some(EtatStp::Transmet));
        assert_eq!(sw2.ports[1].vlans, None);
        assert_eq!(
            sw2.ports[0].en_face,
            Some(Bout {
                machine: "sw1".into(),
                interface: "swp25".into()
            })
        );
    }

    #[test]
    fn un_switch_arrete_montre_ce_que_le_lab_prevoit() {
        let lab = lab();
        let switchs: Vec<&Machine> = lab.machines.iter().collect();
        let fiches = assembler(&lab, &switchs, &[None, None]);
        assert!(!fiches[0].en_marche);
        assert_eq!(fiches[0].racine, None);
        assert!(fiches[0].ports.iter().all(|p| p.stp.is_none()));
    }

    #[test]
    fn lit_les_vlan_de_chaque_port() {
        let sortie = r#"1 1 8000.1 8000.1
[]
[{"ifname":"swp1","vlans":[{"vlan":10,"flags":["PVID","Egress Untagged"]}]},{"ifname":"swp25","vlans":[{"vlan":1,"flags":["PVID","Egress Untagged"]},{"vlan":10},{"vlan":20,"vlanEnd":22}]},{"ifname":"swp2","vlans":[]}]"#;
        let lu = lire(sortie);
        assert_eq!(
            vlans_lus(&lu, "swp1"),
            VlansDuPort {
                natif: Some(10),
                etiquetes: vec![]
            }
        );
        assert_eq!(
            vlans_lus(&lu, "swp25"),
            VlansDuPort {
                natif: Some(1),
                etiquetes: vec![10, 20, 21, 22]
            }
        );
        assert_eq!(vlans_lus(&lu, "swp2"), VlansDuPort::default());
    }

    #[test]
    fn un_pont_retire_par_une_panne_ne_casse_pas_la_lecture() {
        let lu = lire("null\nnull\nnull\n");
        assert_eq!(lu.pont.stp_state, 0);
        assert!(lu.pont.root_id.is_none());
        assert!(lu.ports.is_empty());
        assert_eq!(lire_le_pont("1 1 8000.1 1000.2").vlan_filtering, 1);
    }
}
