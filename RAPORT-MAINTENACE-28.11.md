# Raport maintenance: RevoStream, 28.11.2026

Gałąź `feature/gpui-rewrite`, commit bazowy `cae74c3`, wersja `0.5.0-pre1`.

## Zakres i metoda

Raport powstał przez **statyczną lekturę kodu**. Objęła ona głównie IPC i transport, proces `revo-engine`,
`revo-backend` (preview, nagrywanie, stream, browser, ustawienia, logi), klienta silnika w `revo-gpui`,
workflow release i skrypty pakujące Linuksa.

Nie wykonano:

- testów, `cargo check`, clippy, `cargo audit` i profilowania; nie ma tu zmierzonych liczb, a wartości są wyliczone z kodu,
- pełnej lektury `source_ops.rs`, `sources/helpers.rs`, widoków GPUI i adaptera `src-tauri`,
- przeglądu niezacommitowanych zmian w `settings_modal.rs` i `settings_state.rs`,
- weryfikacji na Windows i macOS.

**Priorytety:** P0 = przed wydaniem, P1 = najbliższa iteracja, P2 = planowo, P3 = porządki.

**Pewność:** `[K]` = wynika wprost z przeczytanego kodu. `[W]` = wniosek zależny od zachowania
libobs/GPUI/systemu, wymaga potwierdzenia w działaniu.

Skróty ścieżek: `backend/` = `crates/revo-backend/src/`, `core/` = `crates/revo-core/src/`,
`gpui/` = `crates/revo-gpui/src/`.

## Najpierw do zrobienia

| # | Punkt | Skutek |
|---|---|---|
| 1 | STAB-01 | utrata lub uszkodzenie nagrania po awarii UI |
| 2 | STAB-02 | zakończenie silnika (i transmisji) przez krótki timeout odczytu |
| 3 | STAB-03 | uszkodzony profil zastąpiony domyślnym, utrata klucza streamu |
| 4 | SEC-01, SEC-02 | przejęcie połączenia UI z silnikiem przez lokalny proces |
| 5 | PERF-01 | prawdopodobny nieograniczony wzrost pamięci GPU przez podgląd |
| 6 | STAB-04 | UI pokazuje LIVE/REC po zerwaniu wyjścia |

---

## 1. Stabilność

### STAB-01 (P0) [K/W] Brak kontrolowanego zamknięcia po rozłączeniu UI — PATCHED
- **PATCHED:** każda ścieżka wyjścia pętli i SIGTERM/SIGINT/SIGHUP zamykają backend; sprawdzone na OBS 32.1.2 (Linux): po zerwaniu gniazda i po SIGTERM MP4 się odtwarza. Nie objęte: twarda awaria samego silnika (format odporny na awarie) i ponowne połączenie UI (STAB-07).
- **Gdzie:** `backend/engine.rs` (`serve_connection`), `backend/bin/revo-engine.rs:102-106`
- **Problem:** po EOF pętla kończy się bez `backend.shutdown()`. W crate nie ma `Drop` dla `ObsBackendRuntime`
  ani `ObsRuntime` [K]. Po awarii UI proces wychodzi z aktywnymi wyjściami, więc MP4 może nie zostać sfinalizowany [W].
- **Naprawa:** wywołać idempotentne `shutdown()` na każdej ścieżce wyjścia; obsłużyć SIGTERM. Domyślnie
  nagrywać do MKV lub hybrid/fragmented MP4. Rozważyć okno na ponowne połączenie UI podczas transmisji.
- **Kryterium:** po `kill -9` UI podczas nagrywania plik się odtwarza.

### STAB-02 (P0) [K] Timeout 150 ms może zakończyć sesję albo rozsynchronizować protokół — PATCHED
- **PATCHED:** inkrementalny `FrameReader` (`core/wire.rs`) zachowuje odebrane bajty po timeoutcie; testy fragmentacji po 1 bajcie i przerw dłuższych niż interwał podglądu.
- **Gdzie:** `backend/engine.rs` (`read_request`), `gpui/services/engine.rs:186-205`
- **Problem:** timeout podglądu obejmuje też `read_exact`. Przerwa w trakcie *payloadu* daje `Ok(None)`, czyli
  rozłączenie. Timeout po odczytaniu 1-3 bajtów *nagłówka* gubi te bajty i kolejny odczyt jest przesunięty.
  Klient ma ten sam problem z nagłówkiem.
- **Naprawa:** trwały bufor odczytu i inkrementalny parser; timeout oznacza tylko „brak pełnej ramki".
- **Kryterium:** test wysyłający ramkę po 1 bajcie co 200 ms.

### STAB-03 (P0) [K] Nieatomowy zapis i nadpisanie uszkodzonych ustawień — PATCHED
- **PATCHED:** atomowy zapis, `.bak` ostatniego poprawnego profilu, uszkodzony plik zachowany jako `.corrupt-<czas>`. Nie objęte: powiadomienie w UI (jest wpis w logu).
- **Gdzie:** `backend/settings/core.rs:104-146,256-269`, `core/settings.rs:248-256`
- **Problem:** `fs::write` obcina plik przed zapisem. Błędny JSON daje ustawienia domyślne, które
  `load_settings_from_paths` **od razu zapisuje** na oryginał. Przepada m.in. `stream_key`. Sam odczyt ustawień wykonuje dwa zapisy.
- **Naprawa:** wspólny `atomic_write` (plik tymczasowy w tym samym katalogu, `sync_all`, `rename`); kopia `.bak`;
  uszkodzony plik przenieść do `.corrupt-<czas>` i powiadomić użytkownika. Zapisywać tylko przy zmianie.
- **Dotyczy też:** profili pluginów, kolekcji scen, motywów, `global.ini`.

### STAB-04 (P0) [K] Stan LIVE/REC to „wskaźnik niepusty" — PATCHED
- **PATCHED:** stan z sygnałów libobs (Starting/Active/Reconnecting/Failed) wypychany do UI. Sprawdzone z prawdziwym serwerem RTMP: odmowa, zerwanie, powrót, stop w trakcie wznawiania. Pełny dysk niesprawdzony.
- **Gdzie:** `backend/obs_service.rs:377-378`
- **Problem:** snapshot nie sprawdza `obs_output_active`. Po zerwaniu RTMP lub zapełnieniu dysku UI nadal
  pokaże aktywność, a ponowny start zwróci „already active" (`streaming.rs:5`, `recording.rs:5`).
- **Naprawa:** sygnały `stop`, `reconnect`, `reconnect_success` i automat stanów
  Starting/Active/Reconnecting/Stopping/Failed; kod i komunikat błędu w snapshotcie.

### STAB-05 (P0) [K/W] Na Linux/macOS stop nie czeka na zatrzymanie wyjścia — PATCHED
- **PATCHED:** oczekiwanie do 10 s na wyjście, potem `force_stop` i 2 s; limity UI 30/40 s. Ścieżka `force_stop` i Windows/macOS niesprawdzone w działaniu.
- **Gdzie:** `backend/runtime/helpers.rs:19-63`
- **Problem:** `wait_output_stopped` poza Windows jest puste [K]. Po `obs_output_stop` od razu następuje
  `release`, co może wymusić zatrzymanie i uciąć końcówkę [W]. UI ponadto zabija silnik po 3 s (`gpui/services/engine.rs:433-449`).
- **Naprawa:** czekać na sygnał `stop` z limitem (np. 10-30 s), potem `force_stop`. Limit UI musi być dłuższy od limitu silnika.

### STAB-06 (P0) [K] Panika na bajcie NUL w ścieżce lub URL — PATCHED
- **PATCHED:** wartości użytkownika bez `unwrap`; start nagrania/streamu odrzuca NUL z komunikatem.
- **Gdzie:** `backend/runtime/encoders.rs:329,380,451,455`
- **Problem:** `CString::new(wartość_użytkownika).unwrap()`. JSON dopuszcza `\u0000`, `trim` go nie usuwa; panika kończy silnik.
- **Naprawa:** zwracać `Result`, a literały zamienić na `c"..."`. Przejrzeć pozostałe `unwrap` w `encoders.rs`
  (64 trafienia `unwrap/expect/panic!`, w większości stałe literały) i `helpers.rs`.

### STAB-07 (P1) [K] Awaria silnika jest nieodwracalna w danej sesji — PATCHED
- **PATCHED:** automatyczny restart (1, 2, 4 s; maks. 3 na 5 min) z odtworzeniem scen, bez wznawiania nagrania i streamu; potem przycisk „Restart engine". Panika żądania nie kończy usługi. Sprawdzone przez `kill -9` prawdziwego silnika. Nie objęte: wykrywanie zawieszonego (żyjącego) silnika i tryb awaryjny bez wtyczek. W jednej próbie z oknem silnik wstał po wyczerpaniu limitu; test bez okna tego nie odtworzył, a jedyną drogą w kodzie jest przycisk, więc prawdopodobnie było to kliknięcie.
- **Gdzie:** `gpui/services/mod.rs:104-108`, `core/service.rs:603-625`
- **Problem:** błąd startu to `expect` w workerze, więc kolejne wywołania dostają tylko `Disconnected` (komentarz
  o zachowaniu komunikatu jest nieprawdziwy). Brak supervisora i reconnectu; jedna panika kończy worker.
- **Naprawa:** fabryka zwracająca `Result`, `catch_unwind` na granicy żądania, restart z backoffem i limitem,
  odtworzenie scen, ekran „silnik zatrzymany, uruchom ponownie".

### STAB-08 (P1) [K] Możliwy deadlock obu procesów przy dużym żądaniu — PATCHED
- **PATCHED:** osobne wątki czytania i pisania po obu stronach, limit zapisu 10 s, podgląd newest-wins; test dużych transferów w obie strony.
- **Gdzie:** `backend/engine.rs` (`send_preview_frame`), `gpui/services/engine.rs:150-172`
- **Problem:** silnik wypycha ramki blokująco, a UI czyta tylko w trakcie własnych żądań. Jeśli silnik stoi
  w `write_all`, a UI wysyła żądanie większe niż bufor gniazda, obie strony czekają. Brak write timeout.
- **Naprawa:** osobny wątek czytający w UI, kanał zapisu w silniku z newest-wins dla podglądu i `set_write_timeout`.
  Alternatywnie ramki tylko na żądanie (zob. PERF-03).

### STAB-09 (P1) [K] Canvas 8K zrywa połączenie — PATCHED
- **PATCHED:** ramki są skalowane do rozmiaru podglądu, a za duża nie zrywa połączenia. Canvas 8K sprawdzony tylko testem jednostkowym obliczeń.
- **Gdzie:** `core/ipc.rs:43,103`, `backend/runtime/preview.rs:271`, `gpui/services/engine.rs:410`
- **Problem:** 7680x4320 RGBA to ok. 127 MiB przy limicie 64 MiB. Koder nie sprawdza limitu, klient odrzuca ramkę i zamyka strumień.
- **Naprawa:** skalować podgląd do rozmiaru widoku; `encode_preview_frame` powinien zwracać `Result`.

### STAB-10 (P1) [K] Limit 10 s traktuje wolną operację jak utratę silnika — PATCHED
- **PATCHED:** ID w każdym żądaniu, limity per operacja, osobny błąd `Timeout`; spóźnione odpowiedzi są odrzucane (test).
- **Gdzie:** `gpui/services/engine.rs:43,247-281`
- **Problem:** `StartObs` (ładowanie modułów), otwarcie przeglądarki (do 15 s) i RPC (15 s) mogą go przekroczyć. Strumień
  pozostaje otwarty, a komendy nie mają id. Spóźniony snapshot może więc potwierdzić *następną* komendę.
- **Naprawa:** `request_id` w każdej komendzie i odpowiedzi, limity per operacja, odróżnić `Timeout` od `Disconnected`.

### STAB-11 (P1) [K] Błędy komend są gubione — PATCHED
- **PATCHED:** komendy zwracają wynik, błędy z `try_dispatch` trafiają do statusu UI, start/stop nie ginie przy pełnej kolejce (128), błąd odczytu filtrów nie jest już pustą listą. Nie objęte: koalescencja suwaków.
- **Gdzie:** `backend/obs_service.rs:321-329`, `core/service.rs:606-608`, `gpui/app.rs:1735-1747`, `backend/engine.rs`
- **Problem:** `execute` zawsze zwraca `Ok(())`, `Dispatch` ignoruje wynik, kolejka OBS ma 8 miejsc i `QueueFull`
  porzuca komendę. Kolejna udana operacja czyści `last_error`. Błąd w `SourceFilters` jest zwracany jako pusta lista.
- **Naprawa:** skorelowany wynik każdej komendy; retry lub koalescencja suwaków; start/stop nie może zostać cicho porzucony.

### STAB-12 (P1) [K] Podgląd może zwrócić klatkę innego źródła — PATCHED
- **PATCHED:** tylko zrzut sceny trafia do zachowanej klatki i tylko scena z niej korzysta (test).
- **Gdzie:** `backend/runtime/preview.rs:308-316,376-380`
- **Problem:** zrzut pojedynczego źródła trafia do wspólnego `last_preview_frame`. Freeze sceny może go pokazać,
  a nieudany zrzut źródła może zwrócić klatkę sceny. To także ryzyko prywatności.
- **Naprawa:** osobny cache dla programu i dla każdego źródła; publikować w cache sceny tylko przy `capture_scene_output`.

### STAB-13 (P1) [K] Import kolekcji niszczy obecną przed walidacją — PATCHED
- **PATCHED:** plan jest w całości sprawdzany przed podmianą, nieudany import jest cofany, kopia trafia do `*.before-import`. Sprawdzone na żywo trzema uszkodzonymi plikami. Nie objęte: po cofnięciu importu źródła sceny startowej dostają identyfikatory równe nazwom (jak po restarcie).
- **Gdzie:** `backend/scenes/collection_io.rs:510-520`
- **Problem:** po sprawdzeniu, że tablica `scenes` nie jest pusta, następuje `reset_scenes`. Błąd później zostawia częściowy stan.
- **Naprawa:** pełna walidacja i budowa planu, eksport kopii, podmiana, rollback.

### STAB-14 (P1) [K/W] Brak autozapisu scen na ścieżce GPUI — PATCHED
- **PATCHED:** autozapis w silniku (2 s debounce, atomowy) i odtwarzanie przy starcie, wraz z widocznością, głośnością, mute, obrotem i kadrowaniem. Niepełne odtworzenie zachowuje oryginał jako `.unrestored-<czas>`. Nie objęte: blokady scen/źródeł i rotacja kopii.
- **Gdzie:** `backend/scenes/collection_io.rs:307`, `src-tauri/src/lib.rs:389`
- **Problem:** jedyny znaleziony wywołujący `autosave_scene_collection` jest w Tauri [K]. Utrata scen po restarcie
  GPUI wymaga potwierdzenia w działaniu [W].
- **Naprawa:** autozapis w silniku z debounce, atomowy, z rotacją kopii, i odtwarzanie przy `StartObs`.

### STAB-15 (P1) [K] Sesje przeglądarki blokują cały silnik — PATCHED
- **PATCHED:** osobny wątek przeglądarki, mapa sesji nie jest trzymana podczas I/O, zamknięcie czeka maks. 2 s. Przy zawieszonej stronie najgorsza odpowiedź silnika 0,06 s, zamknięcie 0,3 s. Nie objęte: aktor na sesję (wątek jest wspólny) i `sleep` po nawigacji.
- **Gdzie:** `backend/sources/browser_interact.rs:132-204,590-731`
- **Problem:** globalny mutex mapy jest trzymany podczas RPC (do 15 s) i `sleep(900 ms)`. `touch` z wątku IPC czeka
  na ten sam mutex. `close_session` może blokować do 15 s.
- **Naprawa:** klonować `Arc<InteractSession>` i zwalniać mapę przed I/O; aktor na sesję; limity connect/write.

### STAB-16 (P1) [K] Nieskończona nawigacja po zmianie URL — PATCHED
- **PATCHED:** `page_url` jest aktualizowane po udanej nawigacji, URL przechodzi `validate_url`. Pomiar w 14 s: 4 przeładowania przed, 1 po. Nie objęte: `sleep` po nawigacji (STAB-15).
- **Gdzie:** `backend/sources/browser.rs:372-378`, `browser_interact.rs:251,701`
- **Problem:** `page_url` jest niemutowalne, a `navigate_session` go nie aktualizuje. Porównanie pozostaje różne, więc strona ładuje się w każdym cyklu.
- **Naprawa:** `page_url` pod mutexem, aktualizowane po sukcesie. Użyć `validate_url` i zdarzenia load zamiast `sleep`.

### STAB-17 (P1) [K] Procesy Chromium po nieudanym starcie — PATCHED
- **PATCHED:** proces Chromium jest opakowany od razu po starcie, bezczynne sesje czyszczone co 30 s; po `kill -9` silnika nie zostaje żaden proces (Linux). Nie objęte: Job Object na Windows.
- **Gdzie:** `backend/sources/browser_interact.rs:536-541`
- **Problem:** przy timeoutcie jest tylko `child.kill()`, bez `wait()` i bez zabicia grupy: zombie i procesy potomne.
  `reap_idle` działa wyłącznie przy kolejnym `ensure_session`.
- **Naprawa:** opakować dziecko w `InteractProcess` zaraz po `spawn`, czyścić okresowo, na Windows użyć Job Object.

### STAB-18 (P1) [K] Osierocony silnik czekający na `accept` — PATCHED
- **PATCHED:** silnik uruchomiony przez UI ma limit 30 s (Windows), a na Unix nie czeka na `accept`; tryb zewnętrzny czeka bezterminowo z założenia.
- **Gdzie:** `backend/bin/revo-engine.rs:74`
- **Naprawa:** limit czasu accept (np. 15 s) i powiązanie życia z rodzicem (`PR_SET_PDEATHSIG` lub pipe, Job Object).

### STAB-19 (P2) [K/W] Mierniki audio prawdopodobnie zawsze pokazują 0 — PATCHED
- **PATCHED:** mierniki liczone w dB (-60..0) i po id źródła; wcześniej zawsze 0.
- **Gdzie:** `backend/devices/levels.rs:202-210`
- **Problem:** maksimum startuje od `0.0` i jest traktowane liniowo [K]; `obs_volmeter` przekazuje dB, zwykle <= 0 [W].
- **Naprawa:** start od `-inf`, mapowanie zakresu dB (np. -60..0) na procenty, test jednostkowy.

### STAB-20 (P2) [K] Stan adaptera rozjeżdża się z libobs — PATCHED
- **PATCHED:** głośność, mute i blokady są czytane z libobs, blokady i aktywny profil wtyczek przeżywają restart. Sprawdzone na żywo.
- **Gdzie:** `backend/obs_service.rs:600-626,706-715`
- **Problem:** gałąź `SetSourceVolume` nie aktualizuje `source_volumes`; mute jest zmieniane przed wynikiem operacji;
  `SetActivePluginProfile` nie wywołuje trwałego `plugin_profile_set_active`; blokady są tylko w pamięci.
- **Naprawa:** czytać głośność i mute z libobs, zmieniać stan po sukcesie, utrwalać resztę.

### STAB-21 (P2) [K] Błędny fallback FFmpeg i retry streamu — PATCHED
- **PATCHED:** serwer i klucz osobno, klucz z `/` działa (sprawdzone), tylko `rtmp(s)`, kontener wynika z rozszerzenia (MKV sprawdzony). SRT i WHIP dodane przed serią 5 i sprawdzone z serwerem mediamtx (H264+AAC, a w WHIP H264+Opus). Wydania Linux budują OBS z `ENABLE_WEBRTC=OFF`, więc WHIP zgłosi tam brak modułu.
- **Gdzie:** `backend/runtime/streaming.rs:21-25,52-81`, `encoders.rs:335-340,512`
- **Problem:** fallback wymusza protokół `rtmp` także dla innych schematów, a `split_rtmp_url` dzieli po ostatnim `/`
  (klucz zawierający `/` zostanie źle rozdzielony). Nagrywanie ustawia format `mp4` niezależnie od rozszerzenia.
- **Naprawa:** przekazywać serwer i klucz jako osobne pola; wybierać kontener z rozszerzenia; walidować schemat.

### STAB-22 (P2) [K] Nagranie może nadpisać plik — PATCHED
- **PATCHED:** nazwa jest rezerwowana atomowo (`create_new`), brak wolnej nazwy to błąd. Poniżej 256 MB wolnego nagranie nie startuje, a trwające jest domykane. Sprawdzone na małym tmpfs, plik odtwarzalny.
- **Gdzie:** `backend/runtime/helpers.rs:182-207`
- **Problem:** po wyczerpaniu 999 nazw zwracana jest istniejąca ścieżka; między `exists()` a otwarciem jest wyścig.
- **Naprawa:** zwrócić błąd, dodać sekundy do nazwy. Sprawdzać wolne miejsce przed startem i w trakcie.

### STAB-23 (P2) [K] Wyciek `obs_data` na ścieżkach błędu — PATCHED
- **PATCHED:** wrappery `ObsData` i `ObsDataArray`. Nie objęte: source, output, encoder i service.
- **Gdzie:** `backend/scenes/collection_io.rs:351-366`
- **Problem:** `?` po utworzeniu `doc`, `sources`, `scene_order` pomija release.
- **Naprawa:** wrappery RAII dla `obs_data`, array, source, output, encoder i service; ograniczą też powtarzalny unsafe.

### STAB-24 (P2) [K] `unsafe impl Send + Sync` dla `ObsRuntime` — PATCHED
- **PATCHED:** usunięto `Sync`, dodano uzasadnienie `SAFETY`; Tauri się kompiluje. Nie objęte: lint `undocumented_unsafe_blocks` dla starszego kodu.
- **Gdzie:** `backend/lib.rs:175-178`
- **Problem:** komentarz opiera bezpieczeństwo na mutexie, ale silnik używa `ObsRuntime` bez niego (bezpiecznie dzięki jednemu wątkowi).
- **Naprawa:** usunąć `Sync`, jeśli Tauri na to pozwoli; dodać `SAFETY:` i clippy `undocumented_unsafe_blocks`.

### STAB-25 (P3) [K] Możliwa panika parsera chunked HTTP — PATCHED
- **PATCHED:** parser działa na bajtach, test obcięć na każdej pozycji; używany już tylko poza Unix.
- **Gdzie:** `backend/sources/browser_interact.rs:382-396`
- **Problem:** indeksowanie `&str` bajtami może trafić poza granicę UTF-8 (a `start` poza koniec). Panika pod mutexem zatruwa go.
- **Naprawa:** operować na `&[u8]` albo odczytać endpoint z pliku `DevToolsActivePort`.

### STAB-26 (P1) [K] Zrzuty mniejsze niż scena były przycinane — PATCHED
- **Gdzie:** `backend/runtime/preview.rs` (`capture_view_pixels`)
- **Problem:** znalezione w serii 3. `gs_ortho` używało rozmiaru wyjścia, więc miniatury scen i podgląd studio
  pokazywały lewy górny fragment sceny zamiast całości.
- **PATCHED:** rzutowanie w rozmiarze źródła, z zachowaniem proporcji. Potwierdzone pomiarem pikseli przed i po.

### STAB-27 (P0) [K] Adresu `rtmp://` nie dało się zapisać w ustawieniach — PATCHED
- **Gdzie:** `gpui/components/modal/settings_state.rs` (`validate_url` użyte dla `stream_url`)
- **Problem:** znalezione w serii 4. Walidator przyjmował tylko `http(s)://`, więc presety Twitch, YouTube i Facebook
  blokowały zapis ustawień.
- **PATCHED:** osobny `validate_stream_url` i test zapisu każdego presetu.

### STAB-28 (P2) [K] Escape w ustawieniach z niezapisanymi zmianami nic nie pokazuje — PATCHED
- **PATCHED:** Cancel i Escape pytają o porzucenie zmian, pytanie przejmuje klawiaturę. Test GPUI; wygląd niesprawdzony w oknie.
- **Gdzie:** `gpui/components/modal/settings_modal.rs` (`request_cancel`, `discard_confirm`)
- **Problem:** flaga jest ustawiana, ale pytanie o porzucenie zmian nie jest nigdzie rysowane. Przycisk Cancel działa.
- **Naprawa:** narysować potwierdzenie (Odrzuć / Wróć do edycji) i użyć tej samej ścieżki w przycisku Cancel.

### STAB-29 (P1) [K] Ponowny start OBS wywracał silnik — PATCHED
- **PATCHED:** `text-freetype2` trzyma wskaźniki zwolnione przez `obs_shutdown`, co kończyło się SIGSEGV po Stop → Start. Klient daje każdemu startowi nowy proces, a zewnętrzny silnik odmawia zamiast paść. Sprawdzone 4 cyklami na prawdziwym silniku.

### STAB-30 (P1) [K] Wyciek usuniętych scen i pamięć rosnąca z każdym nagraniem — PATCHED
- **PATCHED:** od OBS 31 canvas trzyma referencję do sceny do `obs_source_remove` (ok. 200 kB na scenę). Po zakończeniu wyjścia sterta jest oddawana systemowi (`malloc_trim`): 150 nagrań kończy się na 175 zamiast 310 MiB.

### STAB-31 (P2) [K] Przeładowanie kolekcji zmieniało nazwy źródeł — PATCHED
- **PATCHED:** nowe źródła powstawały, zanim zniknęły stare, i dostawały nazwy `x 2`. Podmiana czeka teraz na kolejkę niszczenia libobs.

---

## 2. Zabezpieczenia

### SEC-01 (P0) [K] Brak uwierzytelniania IPC — PATCHED
- **PATCHED:** Unix: dziedziczony `socketpair`; Windows i tryb zewnętrzny: token 256-bit i handshake z wersją przed pierwszym snapshotem. Sprawdzone na Linuksie, także transport TCP; na Windows niesprawdzone. Named pipe z ACL pozostaje opcją.
- **Gdzie:** `core/transport.rs:173-200`, `backend/bin/revo-engine.rs:74`
- **Problem:** silnik ufa pierwszemu klientowi. Na TCP (Windows) może nim być dowolny lokalny proces, który zna port.
  Pierwszy snapshot zawiera `AppSettings` z `stream_key`, a komendy Export/Import przyjmują dowolne ścieżki.
- **Naprawa:** losowy token 256-bit przekazany przez odziedziczony pipe, handshake przed pierwszym snapshotem (także
  silnik wobec UI), `SO_PEERCRED`/`getpeereid` na Unix. Na Windows docelowo named pipe z ACL użytkownika.

### SEC-02 (P0) [K/W] Przewidywalny plik endpointu w `/tmp` — PATCHED
- **PATCHED:** UI nie używa już pliku endpointu. Plik dla narzędzi zewnętrznych powstaje przez `create_new` z trybem 0600.
- **Gdzie:** `gpui/services/engine.rs:483-500,784-820`, `core/transport.rs:204-220`
- **Problem:** nazwa zależy tylko od PID, błąd `remove_file` jest ignorowany, a UI czyta plik bez sprawdzenia właściciela.
  Inny użytkownik może go podłożyć (sticky bit uniemożliwi usunięcie), a UI połączy się z fałszywym silnikiem i prześle mu ustawienia.
- **Naprawa:** endpoint i gniazdo w `$XDG_RUNTIME_DIR/revo-stream` (0700), plik 0600, `create_new`, walidacja właściciela,
  przerwać start przy nieudanym usunięciu. Najprościej: `socketpair` dziedziczony przez dziecko.

### SEC-03 (P0) [K] Brak limitu alokacji po stronie silnika — PATCHED
- **PATCHED:** limit 8 MiB dla żądań sprawdzany przed alokacją, bufor rośnie z odebranymi danymi. Nie objęte: fuzzing.
- **Gdzie:** `backend/engine.rs` (`read_request`)
- **Problem:** długość u32 powoduje `vec![0; len]` (do ok. 4 GiB) **przed** kontrolą w `decode_frame`. Klient sprawdza limit poprawnie.
- **Naprawa:** sprawdzić `MAX_FRAME_BYTES` przed alokacją (dla żądań UI wystarczy mniejszy limit). Dodać fuzzing dekoderów.

### SEC-04 (P0) [K] Szeroko otwarty Chrome DevTools — PATCHED
- **PATCHED:** Unix: `--remote-debugging-pipe`, zero nasłuchujących portów (sprawdzone z Chromium 149). Windows: bez `--remote-allow-origins`, ale nadal port TCP, niesprawdzone. Profile w katalogu danych z trybem 0700.
- **Gdzie:** `backend/sources/browser_interact.rs:467-491`
- **Problem:** `--remote-allow-origins=*` wyłącza ochronę Origin, a port TCP nie ma uwierzytelniania. Profil z cookies
  leży w przewidywalnym katalogu `/tmp` zależnym od id źródła.
- **Naprawa:** `--remote-debugging-pipe`; do tego czasu usunąć `*`. Profil w prywatnym katalogu danych (0700).

### SEC-05 (P0) [K] Sekrety jawnym tekstem — PATCHED
- **PATCHED:** klucz w systemowym magazynie haseł, zapasowo `secrets.json` 0600; profile i `.bak` migrowane i 0600. Eksport bez klucza, z opcją dołączenia. Sprawdzone na prawdziwym gnome-keyring w izolowanej sesji. Nie objęte: zerowanie pamięci; Keychain i Credential Manager niesprawdzone.
- **Gdzie:** `backend/settings/core.rs`, `settings/profile_obs.rs:5-8`, `runtime/init.rs:172-210`
- **Problem:** klucz streamu i hasło websocket są w JSON bez jawnie ustawionych uprawnień (zwykle 0644), w dwóch kopiach.
  Eksport profilu domyślnie zawiera klucz.
- **Naprawa:** systemowy magazyn (Secret Service, Keychain, Credential Manager), fallback 0600; eksport bez klucza
  domyślnie; typ `Secret` z maskowanym `Debug` i zerowaniem pamięci.

### SEC-06 (P1) [K] Klucz krąży w każdym snapshotcie — PATCHED
- **PATCHED:** snapshot zawiera tylko znacznik; klucz pobiera osobnym żądaniem edytor ustawień.
- **Gdzie:** `core/service.rs:286`, `backend/obs_service.rs:406`
- **Naprawa:** w snapshotcie tylko `has_stream_key`; ustawienia osobnym żądaniem, sekret write-only z „Pokaż" na żądanie.

### SEC-07 (P1) [K] Redakcja logów nie obejmuje treści — PATCHED
- **PATCHED:** znane sekrety oraz login i query adresów usuwane z logów i stderr, pliki 0600. Sprawdzone na żywym silniku.
- **Gdzie:** `backend/logging/debug.rs:10-51`, `obs_logger.rs:386-394`, `browser.rs:433`
- **Problem:** maskowane są tylko nazwy pól. Komunikaty libobs (także na stderr) i URL strony z tokenem w query trafiają do logu bez zmian.
- **Naprawa:** usuwać userinfo, query i znane wartości sekretów; pliki 0600.

### SEC-08 (P1) [K] Root OBS i silnik z niezaufanych lokalizacji — PATCHED
- **PATCHED:** w release bez wyszukiwania w CWD i ścieżce maszyny budującej. Override przez zmienne środowiskowe pozostaje (jawny).
- **Gdzie:** `backend/settings/core.rs:331-381`, `gpui/services/engine.rs:823-845`
- **Problem:** fallback przeszukuje przodków CWD oraz ścieżkę `CARGO_MANIFEST_DIR` maszyny budującej, także w release.
  Z rootu ładowane są biblioteki natywne; podobnie `REVO_ENGINE_BIN` i `REVO_ROOT`.
- **Naprawa:** fallbacki CWD/manifest tylko w `debug_assertions`; w release ścieżki względem pliku wykonywalnego, override tylko jawnie.

### SEC-09 (P1) [K] Natywne pluginy bez weryfikacji — PATCHED
- **PATCHED:** zatwierdzanie po SHA-256, nowe i zmienione wtyczki nie ładują się, zapisywalne dla innych odrzucane; zainstalowane wcześniej zatwierdzane raz. Nie objęte: tryb safe-mode po awarii i osobny ekran zatwierdzania (robi to włączenie wtyczki).
- **Gdzie:** `backend/runtime/init.rs:575-656`
- **Problem:** `.so/.dll/.dylib` działają z pełnymi prawami silnika; blokada jest po nazwie, a zakres katalogu sprawdza
  tekstowe `starts_with`. Domyślnie bez pliku profilu włączone są wszystkie (`plugins_profiles.rs:119`).
- **Naprawa:** nowe pluginy domyślnie wyłączone i zatwierdzane po SHA-256; `Path::starts_with` po canonicalize;
  odmowa dla katalogów zapisywalnych przez innych. Po awarii tryb safe-mode.

### SEC-10 (P1) [K] Mylące ustawienie obs-websocket — PATCHED
- **PATCHED:** opcja usunięta z ustawień, hasło nie jest zapisywane, a stara sekcja w `global.ini` jest usuwana przy starcie. Hasło zapisane wcześniej w profilu pozostaje (SEC-05).
- **Gdzie:** `backend/runtime/init.rs:172-210,459,556-573`
- **Problem:** moduł jest zawsze blokowany, ale włączenie opcji zapisuje hasło, a puste hasło daje `AuthRequired=false`.
- **Naprawa:** ukryć opcję i nie pisać pliku; jeśli wróci, wymagać silnego hasła i loopback.

### SEC-11 (P1) [K] Pliki tymczasowe o stałej nazwie — PATCHED
- **PATCHED:** plik plannera przeniesiony do katalogu danych (0600); gniazda z serii 2.
- **Gdzie:** `backend/runtime/preview.rs:28-50,89-93`, `core/transport.rs:65,133`
- **Problem:** `/tmp/revostream/graphic_planner_init.json` jest pisany i czytany bez ochrony przed symlinkiem.
  `bind` usuwa *dowolny* istniejący plik spod `--socket`.
- **Naprawa:** prywatny katalog runtime; usuwać tylko gniazdo należące do bieżącego użytkownika.

### SEC-12 (P1) [K] Importy bez limitów — PATCHED
- **PATCHED:** import maks. 16 MiB i tylko zwykły plik, motyw maks. 2 MiB po rozpakowaniu i 256 wpisów; import profilu wymienia, co zmienił. Nie objęte: ekran różnic przed importem.
- **Gdzie:** `backend/obs_service.rs:720-766`, `settings/themes.rs:349-454`
- **Problem:** pliki czytane w całości; w `.revotheme` brak limitu rozpakowania (zip bomb). Import profilu może
  podmienić URL streamu i `record_path` bez podglądu zmian.
- **Naprawa:** limit pliku, wpisów i bajtów (`Read::take`); ekran różnic dla URL, ścieżek, custom JS i źródeł.

### SEC-13 (P1) [K] Custom JS i URL z importowanych scen — PATCHED
- **PATCHED:** źródła browser z importu są ukryte do czasu pokazania. Nie objęte: ostrzeżenie dla adresów prywatnych.
- **Gdzie:** `backend/sources/browser_interact.rs:210-242`, `browser.rs:105`
- **Problem:** importowana kolekcja może zawierać URL i JS. HTTP(S) obejmuje też localhost i LAN.
- **Naprawa:** po imporcie źródła web wyłączone do zatwierdzenia; ostrzeżenie dla adresów prywatnych; nie wyłączać sandboxa Chromium.

### SEC-14 (P1) [K] Łańcuch dostaw CI — PATCHED
- **PATCHED:** akcje, Rust, appimagetool (SHA-256) i commit OBS przypięte, token tylko w jednym kroku, `--locked`, Dependabot. Workflow sprawdzone `actionlint`, nieuruchomione na GitHubie. Nie objęte: wersje pakietów choco/apt/brew.
- **Gdzie:** `.github/workflows/release.yml`, `dco.yml:16`, `scripts/linux/package-gpui-bundles.sh:323`, `scripts/linux/build-obs.sh`
- **Problem:** akcje na tagach, a `tim-actions/dco@master` z tokenem i `pull-requests: write`. `GITHUB_TOKEN` jest w env
  całego release, więc widzą go wszystkie skrypty. `appimagetool` z `continuous` bez sumy; OBS po tagu, nie po commicie.
  Rust `stable` bez pinu; `cargo fetch` na Windows bez `--locked`.
- **Naprawa:** pin SHA akcji i narzędzi, token per krok, `rust-toolchain.toml`, `--locked`, weryfikacja commitu OBS, Dependabot/Renovate.

### SEC-15 (P1) [K] Brak automatycznego audytu zależności — PATCHED
- **PATCHED:** audyt w PR i co tydzień. Stan po aktualizacji: 0 nieobsłużonych podatności; przed: 27 (backend), 3 (GPUI), 28 (Tauri). 3 wpisy bez poprawki opisane w `.cargo/audit.toml`. Pozostają ostrzeżenia „unmaintained", m.in. w zależnościach GPUI i `keyring`. Nie objęte: polityka licencji i SBOM.
- **Problem:** w workflow i katalogu głównym nie ma `cargo-deny`/`cargo-audit`; jest pięć osobnych lockfile'ów (4x Cargo, 1x pnpm).
- **Naprawa:** audyt wszystkich lockfile'ów w PR i co tydzień, polityka licencji i źródeł, SBOM. Aktualny stan CVE **nie był sprawdzany**.

### SEC-16 (P2) [K/W] Niepełna weryfikowalność wydań
- **Częściowo (seria 5):** sumy wszystkich pakietów i atestacje GitHub w wydaniach z tagów. Od serii 7 także atestacje wydań dev. Pozostają podpisy Windows i notaryzacja macOS (wymagają certyfikatów).
- **Gdzie:** `.github/workflows/release.yml` (job release dla tagów)
- **Problem:** publikowane są sumy tylko dla Linuksa; w przeczytanych krokach nie widać podpisu Windows ani attestacji.
- **Naprawa:** sumy i podpisy wszystkich plików, GitHub attestations, Authenticode, notaryzacja macOS.

### SEC-17 (P2) [K] Lokalny `.env` z tokenem — PATCHED
- **PATCHED:** lokalny `.env` ma tryb 0600. Nie objęte: skan sekretów w CI.
- **Problem:** zawiera `GITHUB_TOKEN` i ma tryb 0644. Plik jest ignorowany przez Git i nie znaleziono go w historii
  (wartości nie odczytywano).
- **Naprawa:** `chmod 600 .env` albo `gh auth`/keyring; token o minimalnym zakresie. Dodać skan sekretów w CI.

---

## 3. Wydajność

### PERF-01 (P0) [K/W] Prawdopodobny wyciek tekstur podglądu — PATCHED
- **PATCHED:** `FrameRetirement` zwalnia tekstury po 3 renderach bez użycia. Pomiar okna UI: bez poprawki 273 → 568 MiB RSS w 45 s (ok. 7 MiB/s), z poprawką 191 → 190 MiB przez 5 min (w 6. minucie 212 MiB), VRAM na poziomie bazowym. Test 60 min niewykonany.
- **Gdzie:** `gpui/services/mod.rs:28-40`, `gpui/app.rs:1645-1655`, `gpui/windows/preview.rs:134`
- **Problem:** każda klatka tworzy `RenderImage` z nowym ID, a `revo-gpui` nigdzie nie wywołuje `Window::drop_image` [K].
  Atlas GPUI 0.2.2 usuwa wpis przez jawne `remove`, więc tekstury mogą narastać [W]. Skala: 1080p = 7,9 MiB na klatkę;
  przy maksymalnie ok. 6,7 kl./s to teoretycznie do ok. 53 MiB/s.
- **Naprawa:** wołać `drop_image` dla zastąpionej klatki (program, studio, miniatury, okna aux); docelowo jedna tekstura
  aktualizowana w miejscu. Sprawdzić też obrazy `GpuiImage` w `windows/interact.rs:527`.
- **Kryterium:** stabilne RSS i VRAM przez 60 min podglądu.

### PERF-02 (P1) [K] Podgląd zawsze w pełnej rozdzielczości — PATCHED
- **PATCHED:** rozmiar podglądu wynika z okna, skali ekranu i `preview_quality`; miniatury 160x90 zamiast 640x360.
- **Gdzie:** `backend/obs_service.rs:186-192`, `backend/runtime/preview.rs:241-273`
- **Problem:** `capture_screenshot` dostaje `None, None`, więc kod skalowania do okna nie działa, a `preview_quality` nie jest uwzględniane.
- **Naprawa:** rozmiar widoku w żądaniu. 960x540 zamiast 1080p to 4x mniej danych na każdym etapie.

### PERF-03 (P1) [K] Podgląd ograniczony do <6,7 FPS i głodzony przez żądania — PATCHED
- **PATCHED:** niezależny zegar podglądu; pod zalewem ok. 370 żądań/s zmierzono 6,8 kl./s (nominalnie 6,7). Od serii 6: 150/100/66/33 ms zależnie od jakości podglądu; koszt po stronie okna UI niezmierzony. Nie objęte: sekwencyjne zrzuty w trybie studio.
- **Gdzie:** `backend/engine.rs` (`serve_connection`), `gpui/app.rs:1605-1645`
- **Problem:** push następuje wyłącznie po 150 ms ciszy na gnieździe. UI czeka 150 ms **plus** czas zrzutu, a w trybie
  studio robi dwa zrzuty sekwencyjnie. Wypchnięta wcześniej klatka może być nieaktualna.
- **Naprawa:** niezależny zegar z absolutnym terminem, newest-wins, konfigurowalne 15/30/60 FPS.

### PERF-04 (P1) [K] Wielokrotne kopiowanie klatki — PATCHED
- **PATCHED:** BGRA od GPU do tekstury UI (bez zamiany kanałów), odczyt pikseli wprost do własnego bufora, wysyłka bez kopii. Nie objęte: pula buforów, pamięć współdzielona i dmabuf.
- **Gdzie:** `backend/engine.rs` (`frame.pixels().to_vec()`), `core/ipc.rs:103`, `gpui/services/engine.rs:416`, `gpui/services/mod.rs:33-36`
- **Problem:** readback, `to_vec`, bufor enkodera, gniazdo, nowy `Vec`, zamiana kanałów RGBA na BGRA.
- **Naprawa:** zapis nagłówka i pikseli osobno (`write_vectored`), pula buforów, od razu BGRA. Docelowo pamięć
  współdzielona z potrójnym buforem; dmabuf po decyzji ADR.

### PERF-05 (P1) [K/W] Synchroniczny readback w kontekście graficznym OBS — PATCHED
- **PATCHED:** powierzchnie staging wielokrotnego użytku, odczyt 8 ms po zleceniu zamiast natychmiast, kopiowanie blokiem. CPU silnika na klatkę 13,4 → 8,8 ms, mimo większego canvasu (1080p zamiast 720p). Zero zgłoszonych opóźnionych klatek przy nagrywaniu 60 FPS z podglądem 30 FPS.
- **Gdzie:** `backend/runtime/preview.rs:632-767`
- **Problem:** `stagesurface` tworzone i niszczone co klatkę; `map` zaraz po `gs_stage_texture`; kopiowanie pikseli
  przed `obs_leave_graphics` [K]. Może to opóźniać render transmisji [W].
- **Naprawa:** 2-3 wielokrotnie używane powierzchnie i odczyt klatki N-1; kopiować całe wiersze jednym `copy_from_slice`.

### PERF-06 (P1) [K] Jeden wątek silnika na wszystko — PATCHED
- **PATCHED:** fonty i listy urządzeń w osobnym wątku (przeglądarka już wcześniej). Snapshot za `SystemFonts`: 49 → 5 ms. Nie objęte: import i eksport scen oraz `fc-list` przy starcie.
- **Gdzie:** `backend/engine.rs` (`apply_request`)
- **Problem:** `fc-list`, listy urządzeń, import/eksport, CDP i zrzuty blokują komendy oraz podgląd.
- **Naprawa:** pula dla I/O i CDP, wątek libobs tylko dla libobs, priorytet start/stop nad podglądem.

### PERF-07 (P1) [K] Każdy snapshot wykonuje I/O na dysku — PATCHED
- **PATCHED:** katalog wtyczek, profili i typów źródeł w pamięci (5 s, unieważniany komendami). Snapshot p50 przy 20 profilach: 3,0 → 1,2 ms.
- **Gdzie:** `backend/obs_service.rs:407-422`, `settings/plugins_profiles.rs:12-196`, `settings/core.rs:272`
- **Problem:** tworzenie katalogów, skan pluginów, dwukrotna lista profili, odczyt każdego profilu z ponownym skanem
  pluginów (koszt profile x pluginy) oraz wpisy do logu.
- **Naprawa:** cache unieważniany komendą, katalogi raz na start.

### PERF-08 (P1) [K] Pełne snapshoty zamiast delt — PATCHED
- **PATCHED:** odświeżenia scalane (jedno w locie, jedno w kolejce), okno odrysowywane tylko przy nowej klatce, mierniki jako osobny mały komunikat. Nie objęte: delty sekcji snapshotu.
- **Gdzie:** `backend/engine.rs`, `gpui/app.rs:1735-1747,1211-1252`
- **Problem:** silnik odsyła snapshot po komendzie, a UI zaraz prosi o kolejny; potem `notify` trafia do wszystkich paneli.
- **Naprawa:** użyć otrzymanego snapshotu, wersjonować sekcje i wysyłać delty; `notify` tylko przy zmianie; koalescować odświeżenia.

### PERF-09 (P1) [K] Stałe 30 ms opóźnienia na żądanie — PATCHED
- **PATCHED:** usunięto `SETTLE_WINDOW`; test 100 żądań < 1,5 s (wcześniej co najmniej 3 s). Nie objęte: zbiorcze pobieranie ustawień.
- **Gdzie:** `gpui/services/engine.rs:47,251-280`
- **Problem:** `SETTLE_WINDOW` po każdej odpowiedzi blokuje worker. 100 źródeł rozgrzewanych w
  `warm_source_settings` (`gpui/app.rs:1258`) to co najmniej ok. 3 s zajętej kolejki.
- **Naprawa:** po korelacji ID i wątku czytającym usunąć okno; dodać żądanie zbiorcze ustawień lub leniwe pobieranie.

### PERF-10 (P1) [K] Synchroniczne logowanie na wątkach libobs — PATCHED
- **PATCHED:** osobny wątek z ograniczoną kolejką, `BufWriter`, limit 10 MB na plik i 20 plików, trace tylko z `REVO_TRACE`, `VecDeque`. Log w spoczynku: 570 → 0 B/s. Przy przepełnieniu linie są liczone, nie blokują libobs.
- **Gdzie:** `backend/logging/debug.rs:72-121`, `trace.rs`, `obs_logger.rs`
- **Problem:** każdy wpis otwiera plik, a callback alokuje 16 KiB. `libobs-trace` loguje do 4 wpisów/s na scope nawet
  bez diagnostyki, wypierając istotne wpisy z bufora 1000. Nie ma rotacji plików.
- **Naprawa:** ograniczona kolejka i wątek zapisu, `BufWriter`, rotacja i limit rozmiaru, trace opt-in, `VecDeque`.

### PERF-11 (P1) [K] Nowy proces Chromium co ok. 2 s na źródło — PATCHED
- **PATCHED:** jedna trwała przeglądarka na źródło: CPU 26 → 2,8 % rdzenia, procesy w 20 s 71 → 11, strona ładuje się raz. Zawieszona strona nie wstrzymuje zamknięcia (0,1 s). Nie objęte: jedna instancja z kartami.
- **Gdzie:** `backend/sources/browser.rs:153-232,340-443`
- **Problem:** każde widoczne źródło tworzy profil, uruchamia Chromium, zapisuje i dekoduje PNG, usuwa katalog. Strona traci stan.
- **Naprawa:** do czasu ADR-004: jedna trwała instancja z wieloma kartami i limitem równoległości.

### PERF-12 (P2) [K] Ciężka ścieżka Browser Interaction — PATCHED
- **PATCHED:** bez screencastu i oczekiwania 700 ms, identyczne klatki nie są przesyłane, usunięto `--disable-frame-rate-limit`. Klatka statycznej strony ok. 35-50 ms. Nie objęte: ramka binarna zamiast base64 i scalanie ruchu myszy.
- **Gdzie:** `backend/sources/browser_interact.rs:237-313,484-488`, `gpui/windows/interact.rs:497-530,581-608`
- **Problem:** PNG, base64, JSON i ponowne dekodowanie co 120 ms. Dodatkowe oczekiwanie do 700 ms na nieruchomej stronie;
  `--disable-frame-rate-limit` zwiększa obciążenie. Zdarzenia myszy blokują wątki puli.
- **Naprawa:** JPEG/WebP i ramka binarna, pomijanie identycznych klatek, limit FPS, koalescencja ruchu myszy.

### PERF-13 (P2) [K] Callback audio: dwa mutexy i alokacja — PATCHED
- **PATCHED:** callback zapisuje jedną liczbę atomową; poziomy po id źródła, 20 Hz, tylko zmiany. Sprawdzone tonem -24 dB (60 %).
- **Gdzie:** `backend/devices/levels.rs:172-215`
- **Problem:** na każdą aktualizację blokada listy, liniowe szukanie, alokacja nazwy i blokada mapy na wątku audio. Kluczem jest nazwa, nie id.
- **Naprawa:** `AtomicU32` na kanał we własnym kontekście callbacku, bezpiecznie zwalnianym po `remove_callback`;
  osobny lekki push poziomów 20-30 Hz.

### PERF-14 (P2) [K/W] Start ignoruje skonfigurowane FPS i bitrate — PATCHED
- **PATCHED:** silnik GPUI ignorował **wszystkie** ustawienia wideo (zawsze 720p30, 2500 kb/s). Teraz stosuje canvas, wyjście, FPS, filtr, próbkowanie i bitrate; zmiana w locie, odmowa przy aktywnym wyjściu. Sprawdzone `ffprobe`. Nie objęte: wybór enkodera, rate control, preset, profil, kanały audio i format nagrania z ustawień.
- **Gdzie:** `backend/runtime/init.rs:889-904`, `runtime/helpers.rs:118-139`, `encoders.rs:351-358`
- **Problem:** start wideo zawsze 1280x720/30 [K]; zmiana rozdzielczości wymusza 30 FPS. Fallback FFmpeg ma stałe
  2500/160 kb/s. Czy rozdzielczość jest korygowana później po stronie UI, wymaga potwierdzenia [W].
- **Naprawa:** jedna konfiguracja wideo przekazywana już w pierwszym `obs_reset_video`; blokada zmian przy aktywnym wyjściu.

### PERF-15 (P3) [K] Profil release i budowanie — PATCHED
- **PATCHED:** zmierzone i odrzucone: thin LTO z `codegen-units = 1` nie przyspiesza silnika (7,0 vs 7,7 ms na klatkę), a tylko zmniejsza plik (8,4 → 6,2 MB) kosztem builda.
- **Problem:** brak `[profile.release]` w manifestach i wspólnego workspace: osobne `target/` i lockfile'e.
- **Naprawa:** zmierzyć `lto = "thin"`, `codegen-units = 1`, `strip = "debuginfo"` z zachowaniem symboli osobno.
  **Nie** włączać `panic = "abort"`, dopóki STAB-07 ma używać `catch_unwind`. Workspace po usunięciu Tauri.

---

## 4. Jakość i obserwowalność

### QA-01 (P0) [K] Brak bramki jakości dla PR — PATCHED
- **PATCHED:** `ci.yml`: core+GPUI oraz backend z libobs. Nieuruchomione na GitHubie.
Workflow obejmują DCO, diagnostykę macOS i release. Dodać job PR: `scripts/core/verify.sh`, clippy oraz testy.

### QA-02 (P1) [K] `verify.sh` pomija krytyczny kod — PATCHED
- **PATCHED:** `scripts/core/verify-backend.sh`; oba skrypty przechodzą lokalnie. GPUI sformatowane, więc `verify.sh` nie zatrzymuje się już na fmt.
Nie sprawdza `revo-backend` ani `revo-gpui --features obs-backend`. Dodać osobny job z libobs; bez niego regresje silnika są
widoczne dopiero przy wydaniu.

### QA-03 (P1) Testy odporności IPC — PATCHED
- **PATCHED:** losowa fragmentacja, ucięcie na każdym bajcie, 5000 uszkodzonych strumieni, równoległe duże odpowiedzi; wolny odbiorca i `kill -9` z wcześniejszych serii.
Fragmentacja, ramka za duża, EOF w połowie, wolny odbiorca, `kill -9` każdej ze stron, spóźniona odpowiedź, równoległy duży zapis.

### QA-04 (P1) Testy długotrwałe i sanitizery
- **Częściowo (seria 7):** `scripts/core/soak.py` i `sanitize.sh`. ASan czysty dla core i backend, TSan dla core, pełny dysk i zerwana sieć sprawdzone, test 7 min z nagrywaniem bez wzrostu pamięci i deskryptorów. Pozostają: pełne 8 h, VRAM, TSan dla backendu i Miri.
8 h stream i nagranie z pomiarem RSS/VRAM/deskryptorów; zapełniony dysk; zerwana sieć; ASan/TSan dla części FFI; Miri dla czystego Rust.

### QA-05 (P2) Metryki i raport awarii — PATCHED
- **PATCHED:** liczniki klatek render/encode/sieć w snapshocie i co minutę w logu, kod wyjścia lub sygnał w komunikacie o restarcie, lokalne raporty panik bez sekretów (nigdzie nie są wysyłane). Nie objęte: opóźnienie IPC, wiek klatki i raporty dla SIGSEGV.
Pominięte klatki render/encode, opóźnienie IPC, wiek klatki, stan reconnect, kod wyjścia silnika. Lokalny raport awarii bez sekretów, wysyłany wyłącznie za zgodą.

### QA-06 (P3) [K] Duże moduły
- **Częściowo (seria 7):** testy wyniesione do osobnych plików (`app.rs` 5910 → 5131, `settings_modal.rs` 3133 → 2674, `engine.rs` 1469 → 937, `wire.rs` 736 → 461), stan źródeł do `source_flags.rs`. Pozostaje podział samego kodu widoków.
`gpui/app.rs` ma 5646 linii, `settings_modal.rs` 3011, `source_properties_modal.rs` 2657, `source_ops.rs` 1751.
Dzielić przy okazji zmian, w osobnych commitach.

---

## 5. Proponowana kolejność

1. **Ochrona danych użytkownika:** STAB-01, 03, 05, 06, 14.
2. **IPC v2 (jedna spójna przebudowa):** STAB-02, 08, 10, 11, SEC-01, 02, 03, PERF-03, 09. Wersja protokołu w handshake.
3. **Szybkie poprawki:** STAB-09, 12, 16, 17, 18, SEC-04, 10, 17, PERF-01, 02.
4. **Niezawodność transmisji:** STAB-04, 07, 15, 21.
5. **Sekrety i łańcuch dostaw:** SEC-05 do 09, SEC-11 do 16, QA-01, QA-02.
6. **Wydajność po zmierzeniu bazy:** PERF-04 do 08, PERF-10 do 15.

## 6. Co już jest zrobione dobrze

- libobs jest odseparowany od UI w osobnym procesie, kolejka komend jest ograniczona.
- Klient IPC ogranicza rozmiar ramek przed alokacją i waliduje wymiary obrazu.
- Parser endpointów odrzuca adresy TCP inne niż loopback.
- Nazwy profili i motywów są oczyszczane; URL snapshotów ograniczono do HTTP/HTTPS.
- Wątek źródła browser jest dołączany (`join`) przed zniszczeniem źródła, a volmetery są śledzone do odpięcia.
- Buildy release używają `--locked`, a uprawnienia workflow release domyślnie są tylko do odczytu.
