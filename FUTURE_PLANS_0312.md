# FUTURE PLANS — 2026-12-03

## Move Transition (exeldro/obs-move-transition) w RevoStream

### Cel

Umożliwić wybór transition `move_transition` (plugin **Move Transition** 3.2.2)
w RevoStream, tak aby przełączanie scen animowało pozycje źródeł między scenami.
Opcjonalnie: udostępnić też filtry Move (`move_source_filter`, `move_value_filter`,
`move_transition_override_filter`, ...).

### Stan obecny (ustalenia z 2026-12-03)

- Plugin z release'u
  `move-transition-3.2.2-x86_64-linux-gnu.deb` jest ABI-zgodny z runtime OBS 33
  używanym przez dev-build: `dlopen` z `libobs.so.30` + `libobs-frontend-api.so.30`
  rozwiązuje wszystkie symbole (`OK: plugin resolved`).
- `Depends: libobs0t64 (>= 32.1.0)`; źródła budowane pod OBS 31.1.0. Nie ma
  osobnego linuksowego builda „pod OBS 32/33” — jeden `.deb` obsługuje całe ABI
  `libobs.so.30`.
- Plugin rejestruje transition o ID **`move_transition`**
  (`move-transition.c:3302`) oraz filtry: `move_source_filter`,
  `move_source_swap_filter`, `move_transition_override_filter`,
  `move_value_filter`, `move_action_filter`, `audio_move_filter`.
- **Blocker po stronie Revo:** dozwolone transition kindy są zaszyte w
  `crates/revo-backend/src/scenes/scene_ops.rs:27`
  (`PROGRAM_TRANSITION_TYPES`: `cut`, `fade`, `swipe`, `slide`,
  `fade_to_color`, `luma_wipe`, `stinger`). `set_program_transition` odrzuca
  inne kindy (`unknown transition kind`), a `TransitionProfile` jest walidowany
  względem tej samej listy.
- **Blocker po stronie UI:** `TransitionKind` w
  `crates/revo-gpui/src/components/modules/transitions.rs:40` ma stałe warianty;
  brak `move`, więc nie ma czego wybrać w modalu Transitions.
- Filtry też mają stałą listę: `VIDEO_FILTER_KINDS`/`AUDIO_FILTER_KINDS` w
  `crates/revo-gpui/src/components/modal/source_properties_modal.rs:242` oraz
  mapowanie kind→source id w `crates/revo-backend/src/sources/source_ops.rs`
  (`resolve_filter_source_ids`).
- `move_transition_override_filter` pobiera listę transitionów przez
  `obs_frontend_get_transitions`; w silniku Revo nie ma frontendu OBS, więc
  dostaje pustą listę. Funkcje `libobs-frontend-api` są null-safe (tylko logują
  i wracają), więc ładowanie modułu nie wywala silnika.

### Status (2026-12-04)

Wariant minimalny **wdrożony**:

- `scene_ops.rs`: `("move", "move_transition")` w `PROGRAM_TRANSITION_TYPES`;
  `set_program_transition` i `set_transition_profiles` przyjmują `move`.
  Przed `obs_source_create` sprawdzane jest `obs_source_get_display_name(id)`
  — libobs dla niezarejestrowanego typu tworzy pusty placeholder zamiast
  zwrócić NULL, więc bez tego brak pluginu dawałby czarny program. Błąd ma
  postać `transition not available: move_transition`.
- Fallback: przy wczytaniu kolekcji (`collection_io.rs::apply_transition`) i
  przy pierwszym przełączeniu sceny (`ensure_configured_transition`) brakujący
  typ przełącza się na `fade` z logiem, zamiast blokować zmianę scen.
- GPUI: `TransitionKind::Move` („Move”), bez dodatkowych parametrów (domyślne
  ustawienia pluginu), z podglądem w panelu. Karta/chip `Move` jest widoczny
  tylko, gdy `move-transition` jest wśród `enabled_plugin_modules` (albo kind
  jest aktualnie w użyciu); panel opcji pokazuje informację, gdy plugin nie
  jest włączony.
- Testy: backend `move_is_a_known_kind_and_others_are_not`, GPUI
  `move_is_offered_while_its_plugin_is_enabled` + round-trip `from_value`.
- Do zrobienia ręcznie: przełączenie sceny z `Move` na prawdziwym silniku z
  zainstalowanym pluginem, restart z `move` w `collection.json`.

Nadal otwarte: wariant docelowy (dynamiczna enumeracja), filtry Move,
`libobs-frontend-api.so.30` w paczce release (poniżej). W `nix-shell` OBS
33.0.3 z Nixa ma `libobs-frontend-api.so.30` (SONAME), więc dev-test pluginu
jest tam możliwy.

### Wariant minimalny: dodać kind `move` → `move_transition`

Zakres:

1. `crates/revo-backend/src/scenes/scene_ops.rs`
   - dodać wpis `("move", "move_transition")` do `PROGRAM_TRANSITION_TYPES`;
   - zezwolić na kind w `set_program_transition` i `set_transition_profiles`;
   - na start użyć domyślnych ustawień pluginu (`obs_source_create` bez
     custom settings); ewentualne parametry (switch point, easing, zoom,
     position) dodać później przez `transition_settings`.
2. `crates/revo-gpui/src/components/modules/transitions.rs`
   - nowy wariant `TransitionKind::Move`, wpis w `ALL`, `value()` = `"move"`,
     `label()` = `"Move"`, `from_value("move")` → `Some(Move)`;
   - domyślna długość, `look`/`StageLook`, karta i panel ustawień;
   - `crates/revo-gpui/src/app.rs` — domyślny czas (jeśli match jest
     wyczerpujący) i inne miejsca z `match` po `TransitionKind`.
3. Dostępność pluginu
   - opcję `Move` pokazywać tylko, gdy silnik zaraportował moduł
     `move-transition` (snapshot listy pluginów); w przeciwnym razie ukryć lub
     pokazać „Move Transition plugin not installed”;
   - nie wywalać `unknown transition kind` przy starcie kolekcji, jeśli kind
     `move` jest zapisany, a plugin zniknął — fallback do `fade` + ostrzeżenie.
4. Testy
   - backend: `move` przechodzi walidację, nieznany kind nadal odrzucany;
   - GPUI: mapowanie `from_value`/`value`, round-trip zapisu kolekcji;
   - ręcznie: przełączenie sceny z `Move` animuje źródła, duration działa,
     restart przywraca wybór z `collection.json`.

### Wariant docelowy: dynamiczna enumeracja transitionów

Zamiast kolejnego stałego wpisu:

- Backend: nowa komenda/snapshot z listą dostępnych typów przez
  `revo_lib::obs::obs_enum_transition_types` (binding istnieje w
  `libobs-rs`, `obs.h:691`), z `id`, nazwą (module text) i flagą „built-in”.
- `SceneState`/snapshot: `transition_kinds: Vec<SelectOption>` zamiast stałej
  listy w UI; `set_program_transition` waliduje względem tej listy.
- GPUI: `TransitionKind` zamienić na `String` + metadane z backendu; zachować
  dedykowane panele parametrów dla znanych built-inów, dla nieznanych pokazać
  generyczny formularz z `obs_source_properties` (lub tylko duration).
- Persistencja: kind zapisany jako `String`; przy starcie, jeśli typ nie jest
  dostępny, fallback `fade` + log, bez utraty kolekcji.
- Analogicznie (osobny temat) dynamiczne filtry przez enumerację typów filtrów
  i `obs_source_properties` — obecnie `VIDEO_FILTER_KINDS`/`AUDIO_FILTER_KINDS`
  blokują filtry pluginów.

### Instalacja pluginu (do testów i dla użytkownika)

Rozpakować `.deb` (nie instalować przez dpkg) i położyć:

```
<data>/plugins/move-transition.so
<data>/plugins/data/move-transition/manifest.json
<data>/plugins/data/move-transition/effects/unorm.effect
<data>/plugins/data/move-transition/locale/*.ini
```

gdzie `<data>` to katalog danych Revo:

- dev z roota repo: `data/` (aktywny przy `cargo run` z roota),
- release: `~/.local/share/com.klubuntuprojects.revo/data/` (Linux),
  `%APPDATA%\com.klubuntuprojects.revo\data\` (Windows),
  `~/Library/Application Support/com.klubuntuprojects.revo/data/` (macOS).

Po instalacji: restart silnika i włączenie modułu w **Plugins** (hash SHA-256
trafia do `<data>/plugins/approved.json`). Bez zatwierdzenia moduł się nie
załaduje.

### Ważne: `libobs-frontend-api.so.30` w paczce release

`move-transition.so` ma `NEEDED libobs-frontend-api.so.30`, a release buduje
OBS z `-DENABLE_FRONTEND=OFF` (`scripts/linux/build-obs.sh:24`), więc ta
biblioteka prawdopodobnie **nie trafia** do `revo-root/core/lib`. Do zrobienia
przed ogłoszeniem wsparcia:

- sprawdzić zawartość stagingu (`prepare-runtime.sh` kopiuje całe
  `$OBS_INSTALL/lib`), czy `libobs-frontend-api.so.30` jest obecne;
- jeśli nie: dobudować/dostarczyć `libobs-frontend-api.so.30` (zależności:
  `libobs.so.30`, `libstdc++`, `libgcc_s`; bez Qt) **albo** zbudować plugin
  bez zależności od frontend API (upstream wymaga jej bezwarunkowo w
  out-of-tree build) / dostarczyć stub z no-opami;
- dodać test w `verify-gpui-release.sh` / smoke-teście: `ldd` pluginu bez
  „not found” i wpis `Loading module: move-transition.so` w logu.

### Ograniczenia / decyzje otwarte

- Czy wspieramy tylko transition, czy też filtry Move? Filtry wymagają
  dynamicznej listy filtrów (osobny zakres).
- Czy `move_transition_override_filter` ma sens bez frontendu OBS? Prawdopodobnie
  nie — jego lista transitionów jest pusta; nie obiecywać tej funkcji.
- Licencja: plugin jest GPL-2.0+; przy dołączaniu binarki do paczki sprawdzić
  zgodność z licencją projektu i udokumentować w `CONTRIBUTING.md`/release notes.
- Nazewnictwo UI: „Move” czy „Move Transition”; etykieta modułu to „Move”.
