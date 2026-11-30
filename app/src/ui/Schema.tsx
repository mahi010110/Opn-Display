import { useEffect, useRef, useState } from 'react'

import type { EtatMachine, EtatStp, Lab, MachineLab, Sorte } from '../types'

const ICONE: Record<Sorte, string> = {
  poste: 'i-poste',
  serveur: 'i-serveur',
  routeur: 'i-routeur',
  switch: 'i-switch',
  parFeu: 'i-parefeu',
  stockage: 'i-stockage',
}

/** Ce qu'une machine prend autour de son centre, en pixels : la moitié de sa
 * case, et dessous sa case, son nom et ses adresses. */
const DEMI_CASE = 24
const SOUS_LA_CASE = 62

type Point = { x: number; y: number }
type Etiquette = Point & { texte: string }
/** `inverse` : le nom passe dessous, ou à gauche s'il est de côté, pour
 * rester du côté de son câble quand deux câbles se suivent. */
type Port = Etiquette & { cote: boolean; inverse?: boolean }
/** Sur la ligne d'un switch, le réseau s'écrit sur la ligne s'il y a la
 * place entre deux descentes, sinon juste dessous. */
type Bus = Etiquette & { place: 'sur' | 'dessous' | 'cote' }

/** La largeur d'une étiquette de réseau, en pixels : la police mono fait
 * 6,6 pixels par caractère à 11 pixels, plus ses marges. */
const largeurReseau = (texte: string) => texte.length * 6.6 + 12

interface Trace {
  points: Point[]
  reseau: Etiquette | null
  ports: Port[]
  /** Où poser le voyant de chaque bout, de puis vers. */
  feux: [Point, Point]
}

/** Le voyant d'un port se pose sur le câble, juste au bord de la case. */
const AU_BORD = DEMI_CASE + 7
/** L'écart entre deux câbles qui relient les mêmes machines. */
const ECART_DOUBLE = 12

const duReseau = (m: MachineLab) => m.sorte === 'routeur' || m.sorte === 'switch'

/** Le câble descend du switch `haut` vers une machine posée sous lui. */
function descend(haut: MachineLab, bas: MachineLab): boolean {
  return haut.sorte === 'switch' && !duReseau(bas) && bas.y > haut.y + 5
}

/**
 * Le tracé de chaque câble. Les machines d'un switch descendent d'une même
 * ligne, qui porte leur réseau une seule fois. Un câble qui passerait sur
 * une machine la contourne par le haut.
 */
export function tracer(lab: Lab, largeur: number, hauteur: number): { traces: Trace[]; bus: Bus[] } {
  const place = new Map(lab.machines.map((m) => [m.nom, m]))
  const enPixels = (p: Point) => ({ x: (p.x * largeur) / 100, y: (p.y * hauteur) / 100 })
  const enCent = (x: number, y: number): Point => ({ x: (x * 100) / largeur, y: (y * 100) / hauteur })

  /** Où écrire le nom d'une interface : sur le câble qui part de `a` vers
   * `b`, au-delà de la case et des étiquettes de la machine. */
  const pres = (a: Point, b: Point): Point & { cote: boolean } => {
    const debut = enPixels(a)
    const fin = enPixels(b)
    const dx = fin.x - debut.x
    const dy = fin.y - debut.y
    const longueur = Math.hypot(dx, dy) || 1
    const vertical = Math.abs(dy) > Math.abs(dx)
    let r = vertical ? (dy > 0 ? SOUS_LA_CASE + 12 : DEMI_CASE + 18) : Math.max(DEMI_CASE + 24, longueur * 0.2)
    r = Math.min(r, longueur * 0.45)
    return { ...enCent(debut.x + (dx * r) / longueur, debut.y + (dy * r) / longueur), cote: vertical }
  }

  /** Le point à `r` pixels de `a`, vers `b`. */
  const aupres = (a: Point, b: Point, r: number): Point => {
    const debut = enPixels(a)
    const fin = enPixels(b)
    const longueur = Math.hypot(fin.x - debut.x, fin.y - debut.y) || 1
    const k = Math.min(r, longueur / 2) / longueur
    return enCent(debut.x + (fin.x - debut.x) * k, debut.y + (fin.y - debut.y) * k)
  }

  // Deux câbles entre les mêmes machines, comme deux liens entre deux
  // switchs : chacun garde sa ligne, décalée de côté.
  const paire = (cable: Lab['cables'][number]) => [cable.de.machine, cable.vers.machine].sort().join(' ')
  const doubles = new Map<string, number>()
  for (const cable of lab.cables) doubles.set(paire(cable), (doubles.get(paire(cable)) ?? 0) + 1)
  const deja = new Map<string, number>()
  const bouts = lab.cables.flatMap((cable) => {
    const de0 = place.get(cable.de.machine)
    const vers0 = place.get(cable.vers.machine)
    if (!de0 || !vers0) return []
    const total = doubles.get(paire(cable)) ?? 1
    const rang = deja.get(paire(cable)) ?? 0
    deja.set(paire(cable), rang + 1)
    if (total === 1) return [{ cable, de: de0, vers: vers0, decale: false, nx: 0, ny: 0 }]
    const a = enPixels(de0)
    const b = enPixels(vers0)
    const longueur = Math.hypot(b.x - a.x, b.y - a.y) || 1
    const decalage = (rang - (total - 1) / 2) * ECART_DOUBLE
    const nx = (-(b.y - a.y) / longueur) * decalage
    const ny = ((b.x - a.x) / longueur) * decalage
    const de = { ...de0, ...enCent(a.x + nx, a.y + ny) }
    const vers = { ...vers0, ...enCent(b.x + nx, b.y + ny) }
    return [{ cable, de, vers, decale: true, nx, ny }]
  })
  const descentes = new Map<string, { x: number; y: number; xs: number[]; reseau: string | null }>()
  for (const { cable, de, vers, decale } of bouts) {
    const [sw, bas] = descend(de, vers) ? [de, vers] : descend(vers, de) ? [vers, de] : [null, null]
    if (!sw || !bas || decale) continue
    const ligne = descentes.get(sw.nom) ?? { x: sw.x, y: (sw.y + bas.y) / 2, xs: [], reseau: null }
    ligne.xs.push(bas.x)
    ligne.reseau ??= cable.reseau
    descentes.set(sw.nom, ligne)
  }

  const traces = bouts.map(({ cable, de, vers, decale, nx, ny }): Trace => {
    const [sw, bas] =
      !decale && descend(de, vers) ? [de, vers] : !decale && descend(vers, de) ? [vers, de] : [null, null]
    if (sw && bas) {
      const y = descentes.get(sw.nom)?.y ?? (sw.y + bas.y) / 2
      const [port_sw, port_bas] =
        bas === de ? [cable.vers.interface, cable.de.interface] : [cable.de.interface, cable.vers.interface]
      // Entre la ligne du switch et le haut de la case : le schéma du lab
      // est bas, et ce nom ne doit toucher ni l'une ni l'autre.
      const hautDeLaCase = bas.y - (DEMI_CASE * 100) / hauteur
      const milieu = (y + hautDeLaCase) / 2
      // Le voyant du switch se pose sur la descente de ce câble : la ligne
      // du switch est commune à tous.
      const feuSw = { x: bas.x, y: y + (10 * 100) / hauteur }
      const feuBas = { x: bas.x, y: hautDeLaCase - (7 * 100) / hauteur }
      return {
        points: [sw, { x: sw.x, y }, { x: bas.x, y }, bas],
        reseau: null,
        ports: [
          { x: sw.x, y: (sw.y + y) / 2, cote: true, texte: port_sw },
          { x: bas.x, y: milieu, cote: true, texte: port_bas },
        ],
        feux: sw === de ? [feuSw, feuBas] : [feuBas, feuSw],
      }
    }
    const entre =
      Math.abs(de.y - vers.y) < 1 &&
      lab.machines.some(
        (m) =>
          m !== de &&
          m !== vers &&
          Math.abs(m.y - de.y) < 1 &&
          m.x > Math.min(de.x, vers.x) + 0.5 &&
          m.x < Math.max(de.x, vers.x) - 0.5,
      )
    if (entre) {
      const y = Math.max(4, de.y - 16)
      const ecart = (vers.x - de.x) * 0.12
      const haut = (AU_BORD * 100) / hauteur
      return {
        points: [de, { x: de.x, y }, { x: vers.x, y }, vers],
        reseau: cable.reseau ? { x: (de.x + vers.x) / 2, y, texte: cable.reseau } : null,
        ports: [
          { x: de.x + ecart, y, cote: false, texte: cable.de.interface },
          { x: vers.x - ecart, y, cote: false, texte: cable.vers.interface },
        ],
        feux: [
          { x: de.x, y: Math.max(y, de.y - haut) },
          { x: vers.x, y: Math.max(y, vers.y - haut) },
        ],
      }
    }
    // Le réseau d'un switch qui a ses machines dessous est écrit sur sa ligne.
    const surSaLigne = [de, vers].some((m) => m.sorte === 'switch' && descentes.has(m.nom))
    return {
      points: [de, vers],
      reseau:
        cable.reseau && !surSaLigne ? { x: (de.x + vers.x) / 2, y: (de.y + vers.y) / 2, texte: cable.reseau } : null,
      ports: [pres(de, vers), pres(vers, de)].map((port, j) => ({
        ...port,
        texte: j === 0 ? cable.de.interface : cable.vers.interface,
        inverse: port.cote ? nx < 0 : ny > 0,
      })),
      feux: [aupres(de, vers, AU_BORD), aupres(vers, de, AU_BORD)],
    }
  })

  const bus = [...descentes.values()].flatMap((ligne): Bus[] => {
    if (!ligne.reseau) return []
    const texte = ligne.reseau
    const besoin = largeurReseau(texte) + 24
    const ecarts = (xs: number[]) => {
      const tries = [...new Set(xs)].sort((a, b) => a - b)
      return tries.slice(1).map((b, i) => ({ a: tries[i], b }))
    }
    const plusLarge = (liste: { a: number; b: number }[]) =>
      liste.reduce<{ a: number; b: number } | null>((m, e) => (!m || e.b - e.a > m.b - m.a ? e : m), null)
    // Sur la ligne, entre deux descentes, la jonction du switch comprise.
    const sur = plusLarge(ecarts([...ligne.xs, ligne.x]))
    if (sur && ((sur.b - sur.a) * largeur) / 100 >= besoin) {
      return [{ x: (sur.a + sur.b) / 2, y: ligne.y, texte, place: 'sur' }]
    }
    // Dessous, rien ne descend entre deux machines voisines.
    const dessous = plusLarge(ecarts(ligne.xs))
    if (dessous) return [{ x: (dessous.a + dessous.b) / 2, y: ligne.y, texte, place: 'dessous' }]
    const seule = ligne.xs[0]
    return Math.abs(seule - ligne.x) < 2
      ? [{ x: seule, y: ligne.y, texte, place: 'cote' }]
      : [{ x: (seule + ligne.x) / 2, y: ligne.y, texte, place: 'dessous' }]
  })
  return { traces, bus }
}

function adresses(machine: MachineLab): string {
  const sans_masque = (adresse: string) => adresse.split('/')[0]
  return machine.interfaces
    .flatMap((i) => [
      ...(i.adresse ? [sans_masque(i.adresse)] : []),
      ...(i.sousInterfaces ?? []).map((s) => sans_masque(s.adresse)),
    ])
    .concat((machine.svi ?? []).map((s) => sans_masque(s.adresse)))
    .join(' · ')
}

/** Ce que dit le voyant d'un port qui ne transmet pas. Sans lien, il est
 * éteint, comme la diode d'un vrai switch. */
const NE_TRANSMET_PAS: Partial<Record<EtatStp, string>> = {
  bloque: 'bloqué par STP',
  ecoute: 'STP écoute',
  apprend: 'STP apprend les adresses',
  desactive: 'pas de lien',
}

/**
 * Le schéma du lab : les machines, leurs câbles, et le réseau de chacun. En
 * projet, il montre un lab proposé : rien n'y tourne, rien ne s'ouvre.
 */
export function Schema(props: {
  lab: Lab
  machines: EtatMachine[]
  choisie?: string | null
  onChoisir?: (machine: string) => void
  projet?: boolean
  /** L'état STP des ports des switchs qui tournent, par « machine/port ». */
  ports?: Map<string, EtatStp>
}) {
  const { lab } = props
  const plan = useRef<HTMLDivElement>(null)
  const [taille, setTaille] = useState({ largeur: 950, hauteur: 245 })
  const [survole, setSurvole] = useState<number | null>(null)

  useEffect(() => {
    const element = plan.current
    if (!element) return
    const observateur = new ResizeObserver(([entree]) => {
      const { width, height } = entree.contentRect
      if (width > 0 && height > 0) setTaille({ largeur: width, hauteur: height })
    })
    observateur.observe(element)
    return () => observateur.disconnect()
  }, [])

  const { traces, bus } = tracer(lab, taille.largeur, taille.hauteur)
  const ecrire = (e: Etiquette, classe: string, cle: string) => (
    <span key={cle} className={classe} style={{ left: `${e.x}%`, top: `${e.y}%` }}>
      {e.texte}
    </span>
  )

  /** Un bout de câble qui ne transmet pas : ce qu'en dit son voyant. */
  const arret = (machine: string, port: string) => {
    const etat = props.ports?.get(`${machine}/${port}`)
    const dit = etat && NE_TRANSMET_PAS[etat]
    return dit ? { dit, eteint: etat === 'desactive' } : undefined
  }
  const bloques = lab.cables.map((cable) => [
    arret(cable.de.machine, cable.de.interface),
    arret(cable.vers.machine, cable.vers.interface),
  ])

  return (
    <div className={props.projet ? 'plan plan--projet' : 'plan'} ref={plan}>
      <svg className="cables" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
        {traces.map((trace, i) => (
          <polyline
            key={i}
            className={bloques[i].some(Boolean) ? 'bloque' : undefined}
            points={trace.points.map((p) => `${p.x},${p.y}`).join(' ')}
          />
        ))}
        {traces.map((trace, i) => (
          <polyline
            key={`prise-${i}`}
            className="prise"
            points={trace.points.map((p) => `${p.x},${p.y}`).join(' ')}
            onMouseEnter={() => setSurvole(i)}
            onMouseLeave={() => setSurvole((avant) => (avant === i ? null : avant))}
          />
        ))}
      </svg>
      {traces.map((trace, i) => trace.reseau && ecrire(trace.reseau, 'reseau', `reseau-${i}`))}
      {bus.map((ligne, i) => ecrire(ligne, ligne.place === 'sur' ? 'reseau' : `reseau reseau--${ligne.place}`, `bus-${i}`))}
      {survole !== null &&
        traces[survole]?.ports.map((port, j) =>
          ecrire(
            port,
            ['port', port.cote ? 'port--cote' : '', port.inverse ? 'port--inverse' : ''].join(' ').trim(),
            `port-${survole}-${j}`,
          ),
        )}
      {traces.flatMap((trace, i) =>
        trace.feux.flatMap((feu, j) => {
          const voyant = bloques[i][j]
          if (!voyant) return []
          const cable = lab.cables[i]
          const port = j === 0 ? cable.de.interface : cable.vers.interface
          return [
            <span
              key={`feu-${i}-${j}`}
              className={voyant.eteint ? 'feu' : 'feu feu--bloque'}
              role="img"
              aria-label={`${port}, ${voyant.dit}`}
              title={`${port}, ${voyant.dit}`}
              style={{ left: `${feu.x}%`, top: `${feu.y}%` }}
            ></span>,
          ]
        }),
      )}
      {(lab.vlans?.length ?? 0) > 0 && (
        <div className="vlans">
          {lab.vlans?.map((vlan) => (
            <span key={vlan.id}>
              VLAN {vlan.id}
              {vlan.reseau ? ` : ${vlan.reseau}` : ''}
            </span>
          ))}
        </div>
      )}
      {lab.machines.map((machine) => {
        if (props.projet) {
          return (
            <div key={machine.nom} className="machine" style={{ left: `${machine.x}%`, top: `${machine.y}%` }}>
              <span className="machine-case">
                <i className={'ic ic-24 ' + ICONE[machine.sorte]} aria-hidden="true"></i>
              </span>
              <span className="machine-nom">{machine.nom}</span>
              <span className="machine-ip">{adresses(machine)}</span>
            </div>
          )
        }
        const marche = props.machines.find((m) => m.nom === machine.nom)?.marche ?? 'absente'
        const allumee = marche === 'enMarche'
        const classes = [
          'machine',
          allumee ? '' : 'machine--eteinte',
          props.choisie === machine.nom ? 'machine--choisie' : '',
        ].join(' ')
        return (
          <button
            key={machine.nom}
            className={classes.trim()}
            style={{ left: `${machine.x}%`, top: `${machine.y}%` }}
            onClick={() => props.onChoisir?.(machine.nom)}
            aria-label={`${machine.nom}, ${allumee ? 'en marche' : 'éteinte'}. ${
              machine.sorte === 'switch' ? 'Ouvrir sa fiche' : 'Ouvrir son terminal'
            }`}
          >
            <span className="machine-case">
              <i className={'ic ic-24 ' + ICONE[machine.sorte]} aria-hidden="true"></i>
            </span>
            <span className="machine-nom">{machine.nom}</span>
            <span className="machine-ip">{allumee ? adresses(machine) : 'éteinte'}</span>
          </button>
        )
      })}
    </div>
  )
}
