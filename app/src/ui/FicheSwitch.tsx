import type { EtatStp, FicheSwitch as Fiche, PortDuSwitch } from '../types'
import { Dialogue } from './Dialogue'

const STP: Record<EtatStp, string> = {
  transmet: 'transmet',
  bloque: 'bloqué',
  ecoute: 'écoute',
  apprend: 'apprend',
  desactive: 'désactivé',
}

/** Le mode et les VLAN d'un port, comme `show vlan` les dirait. */
function vlans(port: PortDuSwitch): [string, string] {
  if (!port.vlans) return ['accès', '1']
  const { natif, etiquetes } = port.vlans
  if (etiquetes.length > 0) {
    const sans = natif === null ? ' · sans natif' : natif !== 1 ? ` · natif ${natif}` : ''
    return ['trunk', etiquetes.join(', ') + sans]
  }
  return natif === null ? ['—', 'aucun'] : ['accès', String(natif)]
}

/** Les numéros de port libres, en plages : swp3 à swp26. */
function libres(fiche: Fiche): string | null {
  const pris = new Set(fiche.ports.map((p) => Number(p.nom.replace(/^swp/, ''))))
  const plages: string[] = []
  let debut: number | null = null
  for (let n = 1; n <= fiche.cuivre + fiche.sfp + 1; n++) {
    const libre = n <= fiche.cuivre + fiche.sfp && !pris.has(n)
    if (libre && debut === null) debut = n
    if (!libre && debut !== null) {
      plages.push(debut === n - 1 ? `swp${debut}` : `swp${debut} à swp${n - 1}`)
      debut = null
    }
  }
  return plages.length > 0 ? plages.join(', ') : null
}

function tete(fiche: Fiche, aDesVlan: boolean): string {
  const ports = [`${fiche.cuivre} ports cuivre à 1 Gb/s`]
  if (fiche.sfp > 0) ports.push(`${fiche.sfp} ports SFP+ à 10 Gb/s`)
  const morceaux = [ports.join(', ')]
  if (!fiche.enMarche) {
    morceaux.push('arrêté : la fiche montre ce que le lab prévoit')
  } else if (!fiche.stp) {
    morceaux.push('STP coupé')
  } else {
    morceaux.push(`STP 802.1D, racine : ${fiche.racine === fiche.nom ? 'ce switch' : (fiche.racine ?? 'inconnue')}`)
  }
  if (fiche.enMarche && aDesVlan && !fiche.filtrage) morceaux.push('les VLAN ne sont pas filtrés')
  return morceaux.join(' · ')
}

/**
 * La fiche d'un switch : ce qu'il dit de ses ports. Elle montre et ne règle
 * pas : on règle dans son terminal, et elle y mène.
 */
export function FicheSwitch(props: {
  fiche: Fiche
  aDesVlan: boolean
  onTerminal: () => void
  onFermer: () => void
}) {
  const { fiche } = props
  const reste = libres(fiche)
  return (
    <Dialogue
      titre={`Ports de ${fiche.nom}`}
      classe="dialogue--ports"
      onFermer={props.onFermer}
      pied={
        <button className="oc-btn" onClick={props.onTerminal}>
          <i className="ic i-taper" aria-hidden="true"></i>Terminal de {fiche.nom}
        </button>
      }
    >
      <p className="mono ports-tete">{tete(fiche, props.aDesVlan)}</p>
      <table className="table ports">
        <thead>
          <tr>
            <th>Port</th>
            <th>Type</th>
            <th>Branché à</th>
            <th>Mode</th>
            <th>VLAN</th>
            <th>STP</th>
          </tr>
        </thead>
        <tbody>
          {fiche.ports.map((port) => {
            const [mode, vlan] = vlans(port)
            const stp = port.stp ? STP[port.stp] : '—'
            const arret = port.stp === 'bloque' || port.stp === 'ecoute' || port.stp === 'apprend'
            return (
              <tr key={port.nom}>
                <td className="nom">{port.nom}</td>
                <td className="chiffre">{port.sfp ? 'SFP+ 10 Gb/s' : 'cuivre 1 Gb/s'}</td>
                <td className="chiffre">{port.enFace ? `${port.enFace.machine}, ${port.enFace.interface}` : '—'}</td>
                <td>{mode}</td>
                <td className="chiffre">{vlan}</td>
                <td className={'chiffre' + (arret ? ' stp-bloque' : '')}>{stp}</td>
              </tr>
            )
          })}
          {reste && (
            <tr className="libres">
              <td colSpan={2}>{reste}</td>
              <td colSpan={4}>libres</td>
            </tr>
          )}
        </tbody>
      </table>
    </Dialogue>
  )
}
