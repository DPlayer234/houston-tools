use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use azur_lane::equip::*;
use azur_lane::ship::*;
use azur_lane::skill::*;
use mlua::prelude::*;
use small_fixed_array::{FixedArray, FixedString};

use crate::intl_util::{IntoFixed as _, IterExt as _, LenientU32, TryIterExt as _};
use crate::{context, convert_al};

/// Loads a skill from the Lua state.
pub fn load_skill(lua: &Lua, skill_id: u32) -> LuaResult<Skill> {
    let pg: LuaTable = lua.globals().get("pg").context("global pg")?;
    let skill_data_template: LuaTable = pg
        .get("skill_data_template")
        .context("global pg.skill_data_template")?;
    let skill_benefit_template: LuaTable = pg
        .get("skill_benefit_template")
        .context("global pg.skill_benefit_template")?;
    let skill_world_display: LuaTable = pg
        .get("skill_world_display")
        .context("global pg.skill_world_display")?;

    let skill: LuaTable = skill_data_template
        .get(skill_id)
        .with_context(context!("skill with id {skill_id}"))?;
    let skill_world: Option<LuaTable> = skill_world_display
        .get(skill_id)
        .with_context(context!("skill_world_display with id {skill_id}"))?;

    let name: String = skill
        .get("name")
        .with_context(context!("name of skill with id {skill_id}"))?;
    let max_level: u32 = skill
        .get("max_level")
        .with_context(context!("max_level of skill with id {skill_id}"))?;

    let desc = resolve_skill_desc(&skill)
        .with_context(context!("resolving desc of skill with id {skill_id}"))?;
    let desc_opsi = skill_world
        .map(|t| resolve_skill_desc(&t))
        .transpose()
        .with_context(context!(
            "resolving desc (world) of skill with id {skill_id}"
        ))?;

    let config = crate::model::config();
    if let Some(skill) = config.predefined_skills.get(&skill_id) {
        let mut skill = skill.clone();
        skill.name = name.into_fixed();
        skill.description = desc.into_fixed();
        skill.description_opsi = desc_opsi.map(String::into_fixed);

        return Ok(skill);
    }

    let category: u32 = skill
        .get("type")
        .with_context(context!("type of skill with id {skill_id}"))?;
    let category = convert_al::to_skill_category(category);

    let buff = require_buff_data(lua, skill_id)?;
    let mut context = ReferencedWeaponsContext::default();
    search_referenced_weapons(
        &mut context,
        SkillContext {
            lua,
            skill: &buff,
            skill_id,
            max_level,
            quota: 1,
        },
    )?;

    let benefit_id = skill_id * 100 + max_level;
    let benefit: Option<LuaTable> = skill_benefit_template
        .get(benefit_id)
        .with_context(context!("skill benefit with id {benefit_id}"))?;

    let mut cross_context = ReferencedWeaponsContext::default();
    // only consider `BENEFIT_AID` benefits
    if let Some(benefit) = benefit
        && matches!(benefit.get("type"), Ok(5u32))
    {
        let benefit_skill_ids: Vec<u32> = benefit
            .get("effect")
            .with_context(context!("effect of skill benefit with id {benefit_id}"))?;
        for benefit_skill_id in benefit_skill_ids {
            let buff = require_buff_data(lua, benefit_skill_id)?;
            search_referenced_weapons(
                &mut cross_context,
                SkillContext {
                    lua,
                    skill: &buff,
                    skill_id,
                    max_level,
                    quota: 1,
                },
            )?;
        }
    }

    Ok(Skill {
        buff_id: skill_id,
        category,
        name: name.into_fixed(),
        description: desc.into_fixed(),
        description_opsi: desc_opsi.map(String::into_fixed),
        barrages: context.barrages.into_fixed(),
        new_weapons: context.new_weapons.into_fixed(),
        cross_fleet_barrages: cross_context.barrages.into_fixed(),
    })
}

/// Loads skills from the Lua state.
pub fn load_skills(lua: &Lua, skill_ids: Vec<u32>) -> LuaResult<Vec<Skill>> {
    skill_ids
        .into_iter()
        .map(|id| load_skill(lua, id))
        .collect()
}

fn resolve_skill_desc(table: &LuaTable) -> LuaResult<String> {
    let desc: LuaBorrowedStr = table.get("desc")?;
    let desc_add: LuaTable = table.get("desc_add")?;

    // `add` has nested structure where `add[slot][level]` is to a table where the
    // first element is the replacement text

    let placeholders = const { &["$1", "$2", "$3", "$4", "$5", "$6", "$7", "$8", "$9"] };

    let mut desc = Cow::Borrowed(&*desc);
    for (slot, data_set) in desc_add.sequence_values().enumerate() {
        let data_set: LuaTable = data_set?;
        if let Ok(last) = data_set.get::<LuaTable>(data_set.raw_len())
            && let Ok(text) = last.get::<LuaBorrowedStr>(1)
        {
            desc = Cow::Owned(match placeholders.get(slot) {
                Some(placeholder) => desc.replace(*placeholder, &text),
                None => desc.replace(&*format!("${}", slot + 1), &text),
            });
        }
    }

    Ok(desc.into_owned())
}

struct SkillId(u32);

impl FromLua for SkillId {
    fn from_lua(value: LuaValue, lua: &Lua) -> LuaResult<Self> {
        match value {
            LuaValue::Table(t) => t.get(1),
            _ => u32::from_lua(value, lua),
        }
        .map(SkillId)
    }
}

/// Loads a piece of equipment from the Lua state.
pub fn load_equip(lua: &Lua, equip_id: u32) -> LuaResult<Equip> {
    let pg: LuaTable = lua.globals().get("pg").context("global pg")?;
    let equip_data_statistics: LuaTable = pg
        .get("equip_data_statistics")
        .context("global pg.equip_data_statistics")?;
    let equip_data_template: LuaTable = pg
        .get("equip_data_template")
        .context("global pg.equip_data_template")?;

    // note: the template might not exist for every equip
    let statistics: LuaTable = equip_data_statistics
        .get(equip_id)
        .with_context(context!("equip statistics for id {equip_id}"))?;
    let template: Option<LuaTable> = equip_data_template
        .get(equip_id)
        .with_context(context!("equip template for id {equip_id}"))?;
    let weapon_ids: Vec<u32> = statistics
        .get("weapon_id")
        .with_context(context!("weapon_id for equip with id {equip_id}"))?;
    let skill_ids: Vec<SkillId> = statistics
        .get("skill_id")
        .with_context(context!("skill_id for equip with id {equip_id}"))?;
    let name: String = statistics
        .get("name")
        .with_context(context!("name for equip with id {equip_id}"))?;
    let description: String = statistics
        .get("descrip")
        .with_context(context!("descrip for equip with id {equip_id}"))?;

    let mut weapons = Vec::new();
    for weapon_id in weapon_ids {
        if let Some(weapon) = load_weapon(lua, weapon_id)? {
            weapons.push(weapon);
        }
    }

    let skills: Vec<_> = skill_ids
        .into_iter()
        .map(|SkillId(id)| load_skill(lua, id))
        .try_collect()?;

    macro_rules! stat_bonus {
        ($index:literal) => {{
            match statistics
                .get::<Option<LuaBorrowedStr>>(concat!("attribute_", $index))
                .with_context(context!(
                    "attribute_{} for equip with id {equip_id}",
                    $index
                ))? {
                Some(stat_kind) => Some(EquipStatBonus {
                    stat_kind: convert_al::to_stat_kind(&stat_kind),
                    amount: statistics
                        .get(concat!("value_", $index))
                        .with_context(context!("value_{} for equip with id {equip_id}", $index))?,
                }),
                None => None,
            }
        }};
    }

    let hull_disallowed = match template {
        Some(template) => {
            let forbidden: Vec<u32> = template
                .get("ship_type_forbidden")
                .with_context(context!("ship_type_forbidden for equip with id {equip_id}"))?;
            forbidden
                .into_iter()
                .filter_map(convert_al::to_known_hull_type)
                .collect()
        },
        None => Vec::new(),
    };

    Ok(Equip {
        equip_id,
        name: name.into_fixed(),
        description: description.into_fixed(),
        rarity: convert_al::to_equip_rarity(
            statistics
                .get("rarity")
                .with_context(context!("rarity for equip with id {equip_id}"))?,
        ),
        kind: convert_al::to_equip_type(
            statistics
                .get("type")
                .with_context(context!("type for equip with id {equip_id}"))?,
        ),
        faction: convert_al::to_faction(
            statistics
                .get("nationality")
                .with_context(context!("nationality for equip with id {equip_id}"))?,
        ),
        hull_disallowed: hull_disallowed.into_fixed(),
        weapons: weapons.into_fixed(),
        skills: skills.into_fixed(),
        stat_bonuses: [stat_bonus!(1), stat_bonus!(2), stat_bonus!(3)]
            .into_iter()
            .flatten()
            .collect_fixed_array(),
    })
}

/// Loads equipment pieces from the Lua state.
pub fn load_equips(lua: &Lua, equip_ids: Vec<u32>) -> LuaResult<Vec<Equip>> {
    equip_ids
        .into_iter()
        .map(|id| load_equip(lua, id))
        .collect()
}

/// Loads shadow equipment pieces from the Lua state.
///
/// It turns out that shadow equipment actually doesn't load from the equipment
/// tables but instead only from the weapon tables. To retain some
/// compatability, we still try to use the equipment tables as long as the
/// weapon stored within the equipment is the correct weapon.
pub fn load_wequips(lua: &Lua, equip_ids: Vec<u32>) -> LuaResult<Vec<WEquipLoad>> {
    equip_ids
        .into_iter()
        .map(|id| {
            if let Ok(equip) = load_equip(lua, id)
                && let [weapon] = equip.weapons.as_slice()
                && weapon.weapon_id == id
            {
                return Ok(WEquipLoad {
                    name: equip.name,
                    weapons: equip.weapons,
                });
            }

            if let Some(weapon) = load_weapon(lua, id)? {
                Ok(WEquipLoad {
                    name: weapon
                        .name
                        .clone()
                        .unwrap_or_else(|| FixedString::from_static_trunc("<only weapon>")),
                    weapons: vec![weapon].into_fixed(),
                })
            } else {
                Err(LuaError::external("neither weapon nor equip exists"))
            }
        })
        .collect()
}

/// Loads a weapon from the Lua state.
pub fn load_weapon(lua: &Lua, weapon_id: u32) -> LuaResult<Option<Weapon>> {
    const RLD_MULT_AT_100: f64 = 0.006650724;

    let pg: LuaTable = lua.globals().get("pg").context("global pg")?;
    let weapon_property: LuaTable = pg
        .get("weapon_property")
        .context("global pg.weapon_property")?;
    let weapon_data: LuaTable = weapon_property
        .get(weapon_id)
        .with_context(context!("weapon property for id {weapon_id}"))?;

    let weapon_name = get_weapon_name(&pg, weapon_id)?;
    let weapon_type: u32 = weapon_data
        .get("type")
        .with_context(context!("weapon type in weapon {weapon_id}"))?;

    let reload_max: f64 = weapon_data.get("reload_max")?;
    //let mut fixed_delay = weapon_data.get("auto_aftercast")?;

    let kind = convert_al::to_weapon_kind(weapon_type);
    let fixed_delay = fixed_weapon_delay(kind);

    let data = match RoughWeaponType::from(weapon_type) {
        RoughWeaponType::Bullet => WeaponData::Bullets(get_barrage(lua, weapon_id, &weapon_data)?),
        RoughWeaponType::AntiAir => {
            let mut barrage = get_barrage(lua, weapon_id, &weapon_data)?;

            // It appears that AA barrage data indicates AA guns fire twice.
            // But this doesn't happen because AA guns work way differently.
            for bullet in &mut barrage.bullets {
                bullet.amount -= 1;
            }

            WeaponData::AntiAir(barrage)
        },
        RoughWeaponType::Aircraft => {
            let aircraft_template: LuaTable = pg
                .get("aircraft_template")
                .context("global pg.aircraft_template")?;
            let aircraft: LuaTable = aircraft_template
                .get(weapon_id)
                .with_context(context!("aircraft_template for id {weapon_id}"))?;

            let barrage_template: LuaTable = pg
                .get("barrage_template")
                .context("global pg.barrage_template")?;
            let barrage_ids: Vec<u32> = weapon_data
                .get("barrage_ID")
                .with_context(context!("barrage id in weapon {weapon_id}"))?;

            let mut amount = 0u32;
            for barrage_id in barrage_ids {
                let barrage: LuaTable = barrage_template
                    .get(barrage_id)
                    .with_context(context!("barrage template for id {barrage_id}"))?;

                let senior_repeat: LenientU32 = barrage
                    .get("senior_repeat")
                    .with_context(context!("senior_repeat in barrage {barrage_id}"))?;
                let primal_repeat: u32 = barrage
                    .get("primal_repeat")
                    .with_context(context!("primal_repeat in barrage {barrage_id}"))?;

                amount += (senior_repeat.0 + 1) * (primal_repeat + 1);
            }

            let speed: f64 = aircraft
                .get("speed")
                .with_context(context!("speed in aircraft {weapon_id}"))?;
            let dodge_limit: LenientU32 = aircraft
                .get("dodge_limit")
                .with_context(context!("dodge_limit in aircraft {weapon_id}"))?;

            let health = ShipStat::new()
                .with_base(aircraft.get("max_hp")?)
                .with_growth(aircraft.get("hp_growth")?);

            let weapons: Vec<u32> = aircraft.get("weapon_ID")?;
            let weapons = weapons
                .into_iter()
                .map(|id| load_weapon(lua, id))
                .try_collect::<Vec<_>>()?
                .into_iter()
                .flatten()
                .collect_fixed_array();

            WeaponData::Aircraft(Aircraft {
                aircraft_id: weapon_id,
                amount,
                speed,
                health,
                dodge_limit: dodge_limit.0,
                weapons,
            })
        },
        _ => {
            return Ok(None);
        },
    };

    Ok(Some(Weapon {
        weapon_id,
        name: weapon_name.map(String::into_fixed),
        reload_time: reload_max * RLD_MULT_AT_100,
        fixed_delay,
        kind,
        data,
    }))
}

fn fixed_weapon_delay(kind: WeaponKind) -> f64 {
    match kind {
        WeaponKind::SubGun
        | WeaponKind::Torpedo
        | WeaponKind::AutoMissile
        | WeaponKind::InterceptAircraft => 0.25,
        WeaponKind::MainGun
        | WeaponKind::Bracketing
        | WeaponKind::ManualTorpedo
        | WeaponKind::StrikeAircraft => const { 1.0 / 30.0 },
        WeaponKind::ManualMissile => 0.2,
        WeaponKind::AntiAir | WeaponKind::AntiAirFuze => const { 23.0 / 30.0 },
        _ => 0.0,
    }
}

fn get_weapon_name(pg: &LuaTable, weapon_id: u32) -> LuaResult<Option<String>> {
    let weapon_name: LuaTable = pg.get("weapon_name").context("global pg.weapon_name")?;
    let weapon_name: Option<LuaTable> = weapon_name
        .get(weapon_id)
        .with_context(context!("weapon_name for id {weapon_id}"))?;
    match weapon_name {
        Some(weapon_name) => weapon_name
            .get("name")
            .with_context(context!("name of weapon_name for id {weapon_id}")),
        None => Ok(None),
    }
}

fn get_barrage(lua: &Lua, weapon_id: u32, weapon_data: &LuaTable) -> LuaResult<Barrage> {
    let mut bullets: Vec<Bullet> = Vec::new();
    let bullet_ids: Vec<u32> = weapon_data
        .get("bullet_ID")
        .with_context(context!("bullet id in weapon {weapon_id}"))?;
    let barrage_ids: Vec<u32> = weapon_data
        .get("barrage_ID")
        .with_context(context!("barrage id in weapon {weapon_id}"))?;

    let mut salvo_time = 0.0;
    let mut bullet_time = 0.0;
    for (bullet_id, barrage_id) in bullet_ids.into_iter().zip(barrage_ids) {
        bullet_time =
            get_sub_barrage(lua, &mut bullets, &mut salvo_time, bullet_id, barrage_id, 1)?;
    }

    salvo_time -= bullet_time;

    Ok(Barrage {
        damage: weapon_data.get("damage")?,
        coefficient: weapon_data.get::<f64>("corrected")? * 0.01,
        scaling: weapon_data.get::<f64>("attack_attribute_ratio")? * 0.01,
        scaling_stat: convert_al::weapon_attack_attr_to_stat_kind(
            weapon_data.get("attack_attribute")?,
        ),
        range: weapon_data.get("range")?,
        firing_angle: weapon_data.get("angle")?,
        salvo_time,
        bullets: bullets.into_fixed(),
    })
}

fn get_bullet_hit_count(bullet_id: u32, bullet: &LuaTable) -> LuaResult<u32> {
    if let LuaValue::Table(hit_type) = bullet.get("hit_type")? {
        let interval: Option<f64> = hit_type
            .get("interval")
            .with_context(context!("hit_type.interval in bullet {bullet_id}"))?;
        let time: Option<f64> = hit_type
            .get("time")
            .with_context(context!("hit_type.time in bullet {bullet_id}"))?;

        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        if let Some((interval, time)) = interval.zip(time) {
            return Ok((time / interval) as u32);
        }
    }

    Ok(1)
}

fn get_sub_barrage(
    lua: &Lua,
    bullets: &mut Vec<Bullet>,
    salvo_time: &mut f64,
    bullet_id: u32,
    barrage_id: u32,
    parent_amount: u32,
) -> LuaResult<f64> {
    let pg: LuaTable = lua.globals().get("pg").context("global pg")?;
    let bullet_template: LuaTable = pg
        .get("bullet_template")
        .context("global pg.bullet_template")?;
    let barrage_template: LuaTable = pg
        .get("barrage_template")
        .context("global pg.barrage_template")?;

    let bullet: LuaTable = bullet_template
        .get(bullet_id)
        .with_context(context!("bullet template for id {bullet_id}"))?;
    let barrage: LuaTable = barrage_template
        .get(barrage_id)
        .with_context(context!("barrage template for id {barrage_id}"))?;

    let kind = convert_al::to_bullet_kind(bullet.get("type")?);

    let senior_delay: f64 = barrage
        .get("senior_delay")
        .with_context(context!("senior_delay in barrage {barrage_id}"))?;
    let senior_repeat: LenientU32 = barrage
        .get("senior_repeat")
        .with_context(context!("senior_repeat in barrage {barrage_id}"))?;
    let primal_repeat: u32 = barrage
        .get("primal_repeat")
        .with_context(context!("primal_repeat in barrage {barrage_id}"))?;

    let hit_count = get_bullet_hit_count(bullet_id, &bullet)?;
    let amount = (senior_repeat.0 + 1) * (primal_repeat + 1) * parent_amount * hit_count;
    *salvo_time += f64::from(senior_repeat.0 + 1) * senior_delay;

    let mut flags = BulletFlags::IGNORE_DIVE;
    let mut shrapnel_parts = Vec::new();

    if let LuaValue::Table(extra_param) = bullet.get("extra_param")? {
        if let Ok(dive_filter) = extra_param.get::<Vec<u32>>("diveFilter") {
            flags = dive_filter.into_iter().fold(BulletFlags::empty(), |a, c| {
                a | convert_al::to_dive_filter(c)
            });

            // `diveFilter` filters out ships with the given oxy state
            // the states are: 1 = surface; 2 = dive
            // having both means the attack hits nothing
            if flags.contains(BulletFlags::IGNORE_SURFACE | BulletFlags::IGNORE_DIVE) {
                return Ok(senior_delay);
            }
        }

        let shrapnel: Option<Vec<LuaTable>> = extra_param.get("shrapnel")?;
        if let Some(shrapnel) = shrapnel {
            for emitter in shrapnel {
                let bullet_id: u32 = emitter
                    .get("bullet_ID")
                    .context("bullet id in emitter for bullet")?;
                let barrage_id: u32 = emitter
                    .get("barrage_ID")
                    .context("barrage id in emitter for bullet")?;

                get_sub_barrage(
                    lua,
                    &mut shrapnel_parts,
                    &mut 0.0,
                    bullet_id,
                    barrage_id,
                    amount,
                )?;
            }

            // return Ok(senior_delay);
        }

        // note: dive filter code above overwrites the flags, so keep this lower
        let ignore_shield: Option<bool> = extra_param.get("ignoreShield")?;
        if ignore_shield == Some(true) {
            flags.insert(BulletFlags::IGNORE_SHIELD);
        }
    }

    if let Some(existing) = bullets.iter_mut().find(|b| b.bullet_id == bullet_id) {
        existing.amount += amount;
    } else {
        let armor_mods: [f64; 3] = bullet.get("damage_type")?;
        let pierce: Option<u32> = bullet
            .get("pierce_count")
            .with_context(context!("pierce_count in bullet {bullet_id}"))?;

        let mut attach_buff = Vec::new();
        let attach_buff_raw: Option<Vec<LuaTable>> = bullet
            .get("attach_buff")
            .with_context(context!("attach_buff in bullet {bullet_id}"))?;

        if let Some(attach_buff_raw) = attach_buff_raw {
            for buff in attach_buff_raw {
                let buff_id: u32 = buff.get("buff_id")?;
                let probability: Option<f64> = buff.get("rant" /* sic */)?;
                let level: Option<u32> = buff.get("level")?;

                attach_buff.push(BuffInfo {
                    buff_id,
                    probability: probability.map_or(1f64, |f| f * 0.0001),
                    level: level.unwrap_or(1),
                })
            }
        }

        let extra = match kind {
            BulletKind::Bomb => {
                let hit_type: LuaTable = bullet
                    .get("hit_type")
                    .with_context(context!("hit_type in bullet {bullet_id}"))?;
                let extra_param: LuaTable = bullet
                    .get("extra_param")
                    .with_context(context!("extra_param in bullet {bullet_id}"))?;

                let spread_x: Option<f64> = extra_param
                    .get("randomOffsetX")
                    .with_context(context!("randomOffsetX in bullet {bullet_id}"))?;
                let spread_y: Option<f64> = extra_param
                    .get("randomOffsetZ")
                    .with_context(context!("randomOffsetZ in bullet {bullet_id}"))?;

                let hit_range = hit_type
                    .get("range")
                    .with_context(context!("range in bullet {bullet_id}"))?;

                BulletExtra::Spread(BulletSpread {
                    spread_x: spread_x.unwrap_or_default(),
                    spread_y: spread_y.unwrap_or_default(),
                    hit_range,
                })
            },
            BulletKind::Beam => {
                // delay: total duration, including senior_delay
                // senior_delay: even without repeat, delay before damage starts
                // delta_delay: damage tick rate
                let delta_delay: f64 = barrage
                    .get("delta_delay")
                    .with_context(context!("delta_delay in barrage {barrage_id}"))?;
                let delay: f64 = barrage
                    .get("delay")
                    .with_context(context!("delay in barrage {barrage_id}"))?;

                BulletExtra::Beam(BulletBeam {
                    duration: delay - senior_delay,
                    tick_delay: delta_delay,
                })
            },
            _ => BulletExtra::None,
        };

        bullets.push(Bullet {
            bullet_id,
            amount,
            kind,
            ammo: convert_al::to_ammo_kind(bullet.get("ammo_type")?),
            pierce: pierce.unwrap_or_default(),
            velocity: bullet.get("velocity")?,
            modifiers: ArmorModifiers::from(armor_mods),
            flags,
            attach_buff: attach_buff.into_fixed(),
            extra,
        });
    }

    bullets.extend(shrapnel_parts);
    Ok(senior_delay)
}

fn search_referenced_weapons(
    rwc: &mut ReferencedWeaponsContext,
    sc: SkillContext<'_>,
) -> LuaResult<()> {
    let max_level = sc.max_level;
    if max_level > 1
        && let Some(level_entry) = sc
            .skill
            .get::<Option<LuaTable>>(max_level)
            .with_context(context!("level entry {max_level} of skill/buff"))?
        && let Some(effect_list) = level_entry.get("effect_list").with_context(context!(
            "effect_list of level entry {max_level} of skill/buff"
        ))?
    {
        search_referenced_weapons_in_effect_entry(rwc, sc, effect_list)?;
        return Ok(());
    }

    let effect_list: Option<Vec<LuaTable>> = sc
        .skill
        .get("effect_list")
        .context("effect_list of skill/buff")?;
    if let Some(effect_list) = effect_list {
        search_referenced_weapons_in_effect_entry(rwc, sc, effect_list)?;
    }

    Ok(())
}

fn search_referenced_weapons_in_effect_entry(
    rwc: &mut ReferencedWeaponsContext,
    sc: SkillContext<'_>,
    effect_list: Vec<LuaTable>,
) -> LuaResult<()> {
    fn get_arg<T: FromLua>(entry: &LuaTable, key: &str) -> LuaResult<T> {
        let arg_list: LuaTable = entry
            .get("arg_list")
            .context("skill/buff effect_list entry arg_list")?;
        arg_list
            .get(key)
            .with_context(context!("skill/buff effect_list entry arg_list {}", key))
    }

    let mut attacks = Vec::new();

    for entry in effect_list {
        let entry_type: LuaBorrowedStr = entry
            .get("type")
            .with_context(context!("skill/buff effect_list entry type: {:#?}", entry))?;

        match &*entry_type {
            "BattleBuffCastSkill" => {
                let skill_id: u32 = get_arg(&entry, "skill_id")?;
                if rwc.seen_skills.insert(skill_id) {
                    let quota: Option<u32> = get_arg(&entry, "quota")?;
                    let skill = require_skill_data(sc.lua, skill_id)?;
                    let sc = SkillContext {
                        skill: &skill,
                        skill_id,
                        quota: quota.unwrap_or(1),
                        ..sc
                    };

                    search_referenced_weapons(rwc, sc)?;
                }
            },
            "BattleBuffCastSkillRandom" => {
                let skill_id_list: Option<Vec<u32>> = get_arg(&entry, "skill_id_list")?;
                if let Some(skill_id_list) = skill_id_list {
                    let quota: Option<u32> = get_arg(&entry, "quota")?;
                    for skill_id in skill_id_list {
                        if rwc.seen_skills.insert(skill_id) {
                            let skill = require_skill_data(sc.lua, skill_id)?;
                            let sc = SkillContext {
                                skill: &skill,
                                skill_id,
                                quota: quota.unwrap_or(1),
                                ..sc
                            };

                            search_referenced_weapons(rwc, sc)?;
                        }
                    }
                }
            },
            "BattleBuffAddBuff" | "BattleSkillAddBuff" => {
                let buff_id: u32 = get_arg(&entry, "buff_id")?;
                if rwc.seen_buffs.insert(buff_id) {
                    let buff = require_buff_data(sc.lua, buff_id)?;
                    let sc = SkillContext {
                        skill: &buff,
                        skill_id: buff_id,
                        quota: 1,
                        ..sc
                    };

                    search_referenced_weapons(rwc, sc)?;
                }
            },
            "BattleSkillFire" | "BattleSkillFireSupport" => {
                let weapon_id: u32 = get_arg(&entry, "weapon_id")?;
                let target: LuaValue = entry.get("target_choise" /* sic */)?;
                let target = match &target {
                    LuaValue::String(s) => s.to_str().ok(),
                    LuaValue::Table(t) => t.get(1).ok(),
                    _ => None,
                };

                if let Some(target) = target
                    && let Some(weapon) = load_weapon(sc.lua, weapon_id)?
                {
                    let target = convert_al::to_skill_target(&target);
                    attacks.push(SkillAttack { target, weapon });
                }
            },
            "BattleBuffNewWeapon" => {
                let weapon_id: u32 = get_arg(&entry, "weapon_id")?;
                if !rwc
                    .new_weapons
                    .iter()
                    .any(|w| w.weapon.weapon_id == weapon_id)
                {
                    let time: f64 = sc
                        .skill
                        .get("time")
                        .with_context(context!("time of buff {}", sc.skill_id))?;

                    if let Some(weapon) = load_weapon(sc.lua, weapon_id)? {
                        rwc.new_weapons.push(BuffWeapon {
                            duration: (time != 0.0).then_some(time),
                            weapon,
                            replace: None,
                        });
                    }
                }
            },
            "BattleBuffShiftWeapon" => {
                let weapon_id: u32 = get_arg(&entry, "weapon_id")?;
                if !rwc
                    .new_weapons
                    .iter()
                    .any(|w| w.weapon.weapon_id == weapon_id)
                {
                    let detach_id: Option<u32> = get_arg(&entry, "detach_id")?;
                    let detach_label_list: Option<Vec<String>> =
                        get_arg(&entry, "detach_labelList")?;

                    let replace = match (detach_id, detach_label_list) {
                        (Some(id), _) => BuffWeaponReplace::Id(id),
                        (_, Some(labels)) => BuffWeaponReplace::Label(
                            labels
                                .into_iter()
                                .map(String::into_fixed)
                                .collect_fixed_array(),
                        ),
                        _ => BuffWeaponReplace::Unknown,
                    };

                    if let Some(weapon) = load_weapon(sc.lua, weapon_id)? {
                        rwc.new_weapons.push(BuffWeapon {
                            duration: None,
                            weapon,
                            replace: Some(replace),
                        });
                    }
                }
            },
            _ => (),
        }
    }

    if !attacks.is_empty() {
        if sc.quota != 1 {
            // multiply attacks by quota
            let quota = usize::try_from(sc.quota).expect("skill quota should not overflow");
            let len = attacks.len() * quota;
            attacks = attacks.into_iter().cycle().take(len).collect();
        }

        merge_attacks(&mut attacks);
        rwc.barrages.push(SkillBarrage {
            skill_id: sc.skill_id,
            attacks: attacks.into_fixed(),
        });
    }

    Ok(())
}

fn merge_attacks(attacks: &mut Vec<SkillAttack>) {
    // count occurences of each attack in the vector
    // and retain only the first of each
    let mut counts = HashMap::<u32, u32>::new();
    attacks.retain(|a| {
        *counts
            .entry(a.weapon.weapon_id)
            .and_modify(|c| *c += 1)
            .or_insert(1)
            == 1
    });

    for attack in attacks {
        // only have to modify inner data if we have a count of least 2
        if let Some(&count @ 2..) = counts.get(&attack.weapon.weapon_id) {
            match &mut attack.weapon.data {
                WeaponData::Bullets(b) | WeaponData::AntiAir(b) => {
                    for b in &mut b.bullets {
                        b.amount *= count;
                    }
                },
                WeaponData::Aircraft(a) => a.amount *= count,
            }
        }
    }
}

/// Calls our `require_buff` Lua helper to get buff data.
fn require_buff_data(lua: &Lua, buff_id: u32) -> LuaResult<LuaTable> {
    lua.globals()
        .call_function("require", format!("gamecfg.buff.buff_{buff_id}"))
}

/// Calls our `require_skill` Lua helper to get skill data.
fn require_skill_data(lua: &Lua, skill_id: u32) -> LuaResult<LuaTable> {
    lua.globals()
        .call_function("require", format!("gamecfg.skill.skill_{skill_id}"))
}

pub struct WEquipLoad {
    pub name: FixedString,
    pub weapons: FixedArray<Weapon>,
}

#[derive(Debug, Default)]
struct ReferencedWeaponsContext {
    barrages: Vec<SkillBarrage>,
    new_weapons: Vec<BuffWeapon>,
    seen_skills: HashSet<u32>,
    seen_buffs: HashSet<u32>,
}

#[derive(Debug)]
struct SkillContext<'a> {
    lua: &'a Lua,
    skill: &'a LuaTable,
    skill_id: u32,
    max_level: u32,
    quota: u32,
}

#[derive(Debug)]
enum RoughWeaponType {
    Bullet,
    Aircraft,
    AntiAir,
    Melee,
    Irrelevant,
}

impl RoughWeaponType {
    fn from(num: u32) -> Self {
        // note: 24 is BEAM, might need other handling
        // note: 4 is air-to-air attacks
        match num {
            1 | 2 | 3 | 16 | 17 | 19 | 23 | 24 | 25 | 28 | 29 | 31 | 32 | 33 => Self::Bullet,
            10 | 11 => Self::Aircraft,
            4 | 22 | 26 | 30 => Self::AntiAir,
            18 => Self::Melee,
            _ => Self::Irrelevant,
        }
    }
}
