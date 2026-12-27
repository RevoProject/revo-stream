# Plan 0.6 i dalej: przeglądarka, nagrywanie, wtyczki Qt

Stan na 23.12.2026, commit `4d083cd`. Uzupełnia ADR-004 i `OBS_CEF_FEASIBILITY.md`.

Oznaczenia: `[T]` = sprawdzone w działaniu, `[K]` = wynika z kodu,
`[S]` = ze źródeł w sieci, `[W]` = wniosek do potwierdzenia prototypem.

## Wynik w skrócie

| Część | Wykonalne? | Jak |
|---|---|---|
| Źródła przeglądarki | tak, `[T]` na Linuksie | natywny `obs-browser` w `revo-engine`, z małą łatką |
| Doki przeglądarki | tak, `[W]` | osobny proces `revo-browser`, każdy dok w swoim oknie |
| Wtyczki Qt | częściowo, `[W]` | opcjonalny dodatek: most `obs-frontend-api` i osobne okno Qt dla każdej wtyczki |

Kolejność: OBS 33 → źródła → doki. Wsparcie Qt to osobna funkcja: nie zależy od przeglądarki
i jest planowane na 0.7.

## Podział na wersje

Braki względem OBS ustalone przez przeszukanie kodu na commicie `4d083cd` `[K]`, poprawione 23.12.

### 0.5.0: główne wydanie
Wychodzi z `main`, z OBS 32.1.2 i bez funkcji z 0.6. Przed tagiem: paczka Windows działa, a macOS
uruchamia się na 13 lub 14. Każda binarka w obu DMG z `build-20261223-0139` deklaruje minimum 12.0
lub starsze `[T]`; samo uruchomienie na 13/14 trzeba sprawdzić na komputerze.

### 0.6.1: nagrywanie, skróty, przeglądarka i OBS 33
Zakresy 0.6.1 i 0.6.2 wychodzą razem jako główne wydanie 0.6.0. Kolejna poprawka to 0.6.3, bo paczki
testowe miały już numery 0.6.1 i 0.6.2.
Gałąź `feature/0.6-recording`; na `main` trafia po wydaniu 0.5.0. Gotowe:
- **Replay Buffer**: zapis ostatnich sekund przyciskiem, skrótem albo automatycznie przy transmisji.
  Używa enkoderów nagrania, jeśli ono trwa, więc obraz koduje się raz. `[T]`
- **Nagranie odporne na awarię**: MP4 i MOV zapisuje Hybrid MP4/MOV z libobs, bez późniejszej
  zamiany. Po zabiciu silnika w 8. sekundzie zostaje plik z pierwszymi 6 s. `[T]` Z własnymi opcjami
  muxera zostaje muxer FFmpeg, bo tylko on je rozumie.
- **Osobne ścieżki audio**: zwykłe nagranie zapisywało je już wcześniej (ścieżka 1 oraz te z ścieżek
  2-5, które mają nazwę). `[T]` Wcześniejsza uwaga o samej pierwszej ścieżce dotyczyła tylko wyjścia
  własnego i awaryjnego przez FFmpeg; teraz i one zapisują wszystkie. `[K]`
- **Globalne skróty na Wayland** przez portal `GlobalShortcuts`. System pyta o zgodę i może przydzielić
  inne klawisze. Sprawdzone na atrapie portalu `[T]`; do sprawdzenia na prawdziwym KDE i GNOME.
- **Dzielenie nagrania na pliki** co podany czas, po osiągnięciu rozmiaru albo skrótem. Nowy plik zaczyna
  się od klatki kluczowej, więc może być nieco dłuższy lub większy niż limit. `[T]`
- **Klikanie i pisanie w stronach**: okno Interact używa przeglądarki z OBS, nie osobno zainstalowanej.
  `[T]` Skróty z Ctrl, np. kopiowanie i wklejanie, jeszcze nie docierają do strony.
- **CSS strony w dużym edytorze** z Close i Save. `[T]` Przy okazji naprawione: silnik zapisywał
  tylko adres i rozmiar strony, a pozostałe jej ustawienia pomijał.
- **Nowy układ dolnych paneli**: kafelki narzędzi, a w mniejszym oknie jeden ich rząd pod scenami
  i źródłami. Podgląd wypełnia ramkę także w dużym oknie i w trybie studio. `[T]`
- **Przeciąganie scen i źródeł**, a przyciski przy źródle od razu je zaznaczają. `[T]`
- **Wstecz, dalej i odświeżenie strony** prawym przyciskiem w oknie Interact; wskaźnik przyjmuje kształt,
  którego chce strona. `[T]` na X11.
- **Blokowanie adresów** z listy we właściwościach źródła, z pliku (także `hosts`) albo z adresu
  URL, odświeżanego raz na dobę; bez połączeń WebSocket. `[T]`
- **Ostrzejszy tekst na X11** dzięki wygładzaniu subpikselowemu, jeśli system go używa. `[T]`
- **Zasłona z kółkiem** w oknie Interact, dopóki strona się wczytuje. `[T]`
- **User agent strony** z listy (Chrome, Firefox, Android, iPhone) albo własny. `[T]`
- **Podgląd źródła w osobnym oknie** z menu źródła, ikony w menu i przy serwisach transmisji. `[T]`
- **Pytanie przed usunięciem** sceny lub źródła, z polem do zaznaczenia. `[T]`
- **Mniej pracy bez karty graficznej**: okno 2560x1413 z ruchomą sceną zajmuje ok. 3 rdzeni zamiast 10. `[T]`
- **Ramka okna na Waylandzie**, gdy pulpit jej nie rysuje: pasek z przyciskami, przesuwanie i zmiana
  rozmiaru. `[T]` w Westonie; do sprawdzenia na prawdziwym GNOME.
- **Kreator pierwszego uruchomienia**: pięć kroków (start lub import, motyw, obraz, dźwięk, pierwsza
  scena). Kto ma już profil, widzi zamiast tego raz „Co nowego". `[T]` Import przez okno wyboru
  pliku nie był klikany w teście.
- **Powiadomienia** o początku i końcu nagrywania, streamu i powtórek; kliknięcie zapisanego pliku
  otwiera jego folder. `[T]` dla nagrania i powtórki; stream tylko w teście jednostkowym.
- **Sprawdzanie ścieżek** przy zapisie ustawień: folder nagrań jest tworzony i próbnie zapisywany. `[T]`
- **Mikrofon**: przycisk w nagłówku, skrót wyciszania i push-to-talk dla wszystkich mikrofonów. `[T]` na X11;
  na Waylandzie i Windows niesprawdzone, a na Windows i macOS skróty działają tylko w oknie programu.
- **Sync offset** w mikserze (od -950 ms do 20 s); okno pokazuje wartości z silnika. `[T]` Przy okazji
  „Monitor only" znów nie trafia do nagrania z OBS 33: zmieniony zapis sprawdzony, samo nagranie nie.
- **Duplikowanie sceny** (te same źródła, jak w OBS) oraz **kopiowanie filtrów** między źródłami, z cofaniem. `[T]`
- **Rozdziały** dodawane skrótem; tylko MP4 i MOV, bo w MKV libobs ich nie zapisuje. `[T]`

Do zrobienia:
- **OBS 32.1.2 → 33.0.x** we wszystkich paczkach (etap 0 niżej), razem z kolejnymi funkcjami z 0.6.x
  Skrypty są przygotowane, paczek jeszcze nie zbudowano. `[K]` Nowe wymagania: FFmpeg 8 (na Linuksie
  budujemy go sami), Xcode 26.5, a dla użytkowników macOS 13 lub nowszy.
- **WHIP w paczkach**: Linux buduje OBS z `ENABLE_WEBRTC=OFF`, a na Windows `cargo-obs-build` usuwa
  `obs-webrtc`, więc w 0.5.0 WHIP tam nie działa. `[K]` Na Linuksie trzeba dobudować `libdatachannel`.

- **Źródła przeglądarki (alerty, widżety)**, przeniesione z późniejszej wersji: silnik ładuje `obs-browser` z paczki
  i renderuje stronę. `[T]` na Linuksie, bez karty graficznej; akceleracja ma przełącznik w ustawieniach.
  Łatka `scripts/obs/patch-obs-browser.py` usuwa podpowiedzi oparte na Qt. `[T]` Paczki dla Linuksa
  (`build-cef.sh`) i Windows (`build-obs-browser.ps1`) budują wtyczkę z CEF; Windows sprawdza
  w CI `scripts/core/test-browser.py`. Do zrobienia: interakcja i macOS.
- **Narzędzia deweloperskie (F12)**: F12 albo menu źródła otwiera okno DevTools Chromium (elementy,
  konsola, sieć). `[T]` na X11. Ta sama łatka dodaje do tego procedurę `revo_open_dev_tools`, więc
  nie trzeba otwierać portu debugowania.

### 0.6.2: sceny, projektor i kamera
Gałąź `feature/0.6.2`. Gotowe:
- **Scena jako źródło** w innej scenie, z ochroną przed pętlą, zapisem oraz importem z OBS. `[T]` Dźwięk
  jej źródeł nie ma jeszcze osobnych suwaków w mikserze sceny, która ją pokazuje. `[K]`
- **Zrzut ekranu** do pliku PNG z menu podglądu, menu sceny albo skrótem. `[T]`
- **Projektor pełnoekranowy** na wybranym monitorze, nazwanym od złącza (np. DP-1). `[T]` na X11; nazwy
  na Windows tylko skompilowane, na macOS jest numer, a na Waylandzie monitor wybiera pulpit.
- **Wirtualna kamera**: `[T]` na Linuksie z `v4l2loopback`. Na Windows trzeba ją najpierw zarejestrować
  jako administrator, a macOS przyjmuje ją tylko z podpisanego programu. `[K]`
- **OBS na Windows**: od przejścia na OBS 33 żadna paczka nie znajdowała `libobs-d3d11`, więc OBS nie
  startował. `[T]` Po poprawce startuje w CI na Windows (bieg 52027481960). Paczki mają też biblioteki
  Visual C++, których czysty Windows nie ma, a ich test uruchamia teraz OBS.
- **Przeglądarka OBS na Windows**: w paczkach brakowało `obs-frontend-api.dll`, więc źródła
  przeglądarki nie działały. Dodana, a CI przerywa wydanie, gdy przeglądarka się nie ładuje. Do
  potwierdzenia w kolejnym biegu. `[K]`
- **Replay Buffer na Windows i macOS**: `obs-ffmpeg-mux` nie leżał obok silnika, gdzie szuka go OBS, więc
  zapis kończył się błędem „Failed to create process pipe”. Paczki już go tam mają, a CI zapisuje
  powtórkę z paczki Windows. `[T]` na Linuksie, na Windows do potwierdzenia w kolejnym biegu.
- **Gry Vulkan na Windows**: OBS szuka plików swojej warstwy Vulkan poza naszą paczką i jej nie
  rejestruje, więc przechwytywanie takich gier może nie działać. Do sprawdzenia. `[K]`
- **Nowy identyfikator `com.revoproject.stream`** i przeniesienie danych: pytanie przy pierwszym starcie
  oraz kreator w ustawieniach. Hasła przechodzą razem z danymi, a stary folder zostaje. `[T]` na Linuksie.
- **Cofnięcie usunięcia sceny** przywraca ją ze źródłami; wcześniej wracała pusta. `[T]`
- **Pytanie przed usunięciem** działa też z myszą; wcześniej zamykało je kliknięcie w pole. `[T]`
- **Ikona okna na Linuksie** także bez zainstalowanego skrótu. `[T]` na X11.

### 0.6.x
- źródła przeglądarki na macOS (etap 1 niżej)
- automatyczny bitrate przy słabym łączu, opóźnienie transmisji
- powiadomienie o nowej wersji

### 0.7
Jeszcze nie zaczęte. Uzgodniony zakres:
- **Multiview**: podgląd wielu scen naraz. Jedno kliknięcie daje scenę na podgląd, dwa na program.
- **Nowy wygląd wtyczek** (okno Plugins).
- **Doki przeglądarki** (etap 2 niżej), przeniesione z 0.6.x.
- **Siatka scen jak w vMix**: ikona obok nagłówka Scenes przełącza między dzisiejszą listą a siatką
  miniatur z tytułem sceny pod każdą.
- **Opisy scen**: szary tekst w nawiasie za nazwą, np. `revo_scene (scena demo)`.
- **Zasobnik jak w OBS**: nowa opcja w ustawieniach, żeby minimalizować okno zawsze do zasobnika.
- **Odłączane moduły** (np. Scenes, Sources, Plugins): prawy przycisk na nagłówku modułu i „Detach”
  otwiera go w osobnym oknie, a przeciągnięcie wstawia go z powrotem.
- **Wygodniejszy projektor** sceny i źródła:
  - kursor pokazuje się po ruchu nad projektorem i znika po 3 s bez ruchu
  - menu pod prawym przyciskiem: zamknięcie albo przejście z pełnego ekranu do okna
  - podgląd w oknie ma takie samo menu, z przejściem na pełny ekran
- **Zapamiętany układ okien**: odłączone moduły, doki i projektory wracają po restarcie na swoje
  monitory. Na Waylandzie położenie okna wybiera pulpit.
- **Kolory scen i źródeł**: własny akcent albo domyślny; kolor sceny widać na liście, w siatce
  i w multiview.
- **Suwaki dźwięku zagnieżdżonych scen** w mikserze sceny, która je pokazuje.
- **WHIP w paczkach** na Linuksa i Windows (opis przy 0.6.1).
- **Wtyczki OBS wymagające Qt i `obs-websocket`** (opis niżej), np. do sterowania ze Stream Decka.

### 0.8
Przeniesione z 0.7, bo mocno zmieniają silnik:
- **Multistream**: kilka platform naraz; do ustalenia, czy w wersji otwartej, czy premium
- **Drugi, pionowy obraz** na TikTok i Shorts

Pomysły, bez decyzji:
- **Konta Twitch i YouTube**: logowanie przez przeglądarkę systemową, tytuł i kategoria transmisji
- **Czat i alerty** w jednym panelu, bez doków
- **Automatyka scen**: zmiana sceny według aktywnego okna, czasu lub zdarzenia
- **Natychmiastowa powtórka** jako źródło na scenie, na bazie Replay Buffer
- **Goście przez WebRTC** jako osobne źródła obrazu i dźwięku
- **Dowolne przejścia i filtry z wtyczek**: lista z libobs zamiast stałej (`FUTURE_PLANS_0312.md`)
- **Katalog wtyczek i motywów** z podpisami i sprawdzaniem zgodności z wersją OBS
- **Skrypty** (Lua lub Python), jeśli będzie na nie popyt
- **Własny silnik** na GStreamerze: tylko eksperyment obok libobs, bez terminu

### RevoStream Mobile
Zapowiedziane, bez terminu i numeru wersji. Samodzielna aplikacja albo pilot do RevoStream na
komputerze: sterowanie w sieci lokalnej, z parowaniem.

## Etap 0: OBS 32.1.2 → 33.0.x

- OBS 32.1.2 przypina CEF 6533 (Chromium 127 z 2024 r.), a 33.0.3 przypina CEF 7871
  (Chromium 150). `[K]` Nie warto zaczynać od przeglądarki bez dwóch lat poprawek bezpieczeństwa.
- Lokalne środowisko Nix już używa libobs 33.0.3, a paczki wydania 32.1.2. `[T]`
- OBS 33 trzyma własne wtyczki w katalogu `core`, a stare położenia cudzych wtyczek
  działają tylko do OBS 34. `[S]` Do sprawdzenia: skrypty `prepare-runtime` i katalogi wtyczek w silniku.
- `obs_frontend_callbacks` dostał w 33 nowe metody wirtualne. `[K]` Most dla wtyczek Qt musi być
  kompilowany z nagłówkami dokładnie tej wersji OBS, którą wydajemy.

## Etap 1: źródła przeglądarki

### Dziś
`sources/browser.rs` robi zrzuty PNG zewnętrznym Chromium co 500 ms, bez dźwięku. Wymaga
przeglądarki zainstalowanej przez użytkownika. Silnik blokuje `obs-browser` i `libcef`
(`runtime/init.rs`), a budowy Linux i macOS mają `ENABLE_BROWSER=OFF`.

### Wynik prototypu
Mały program C z libobs 33.0.3 i `obs-browser` 2.27.6 (CEF 150), w Xvfb, bez `QApplication`
i bez frontendu:

- moduł się ładuje, strona renderuje się na GPU libobs z poprawnymi kolorami, `[T]`
- kliknięcie przez `obs_source_send_mouse_click` dociera do strony, `[T]`
- źródło i libobs zamykają się czysto, `[T]`
- **najechanie na element z atrybutem `title` kończy się błędem segmentacji.** `[T]`
  `BrowserClient::OnTooltip` wywołuje `QCoreApplication::instance()->thread()`, a aplikacji Qt
  nie ma. `[K]` Bez łatki tryb interakcji wywracałby cały silnik.

Nie sprawdzono: dźwięku, akceleracji (Xvfb nie ma DRI3), obciążenia, Windows, macOS, Wayland.

### Zakres
1. Budować `obs-browser` z `ENABLE_BROWSER=ON` i `ENABLE_BROWSER_PANELS=OFF`. Sama opcja nie
   wystarczy: `browser-client.cpp` zawsze dołącza nagłówki Qt. `[K]` Łatka usuwa `OnTooltip`
   i te nagłówki, więc źródła nie wymagają Qt. Na macOS wtyczka używa pętli zdarzeń Qt
   (`ENABLE_BROWSER_QT_LOOP`), więc tam potrzebne jest inne rozwiązanie. `[W]`
2. Przygotować w paczkach `libcef`, `obs-browser-page`, pliki `.pak`, `icudtl.dat`, `locales`.
3. Zdjąć blokadę tylko dla modułu z naszej paczki, nie dla dowolnego pliku o tej nazwie.
4. Interakcja: okno `windows/interact.rs` zostaje, a CDP zastępują `obs_source_send_*`.
5. Usunąć własne `browser_source` i zależność od zainstalowanego Chromium. Identyfikator
   i klucze `url`, `width`, `height`, `css` są te same, co w OBS, więc import scen zyska.
6. Zostawić wstrzymywanie źródeł przeglądarki z cudzych kolekcji i szablonów do zgody użytkownika.

### Koszt
Lokalnie sam `libcef.so` ma 423 MB, `locales` 49 MB. Archiwa CEF 7871 od OBS mają 278 MB
(Linux), 335 MB (Windows) i 100 MB (macOS arm64); zawierają też pliki, których nie wydajemy.
Paczki wyraźnie urosną. Do decyzji: jedna duża paczka albo przeglądarka pobierana osobno.

## Etap 2: doki przeglądarki

| Wariant | Zalety | Wady |
|---|---|---|
| A. Ukryte `browser_source` w silniku | najmniej kodu | `obs-browser` blokuje popupy `[K]`, więc część logowań nie zadziała; awaria strony grozi transmisji |
| B. **Osobny proces, własne okna** | natywna klawiatura, IME, schowek i popupy; awaria nie rusza transmisji | dok nie jest wbudowany w okno główne |
| C. Osobny proces, obraz w panelu GPUI | dok w układzie okna | trzeba samemu obsłużyć IME, kursor, popupy, menu |

**Rekomendacja: B w 0.6.2, C później na tym samym procesie.** Wstawienie obcego okna do okna GPUI
odpada jako wspólne rozwiązanie: na Wayland nie ma na to ogólnego mechanizmu. `[S]`

- Nowy program `revo-browser`, uruchamiany dopiero po otwarciu pierwszego doku, z typowanym IPC
  jak `revo-engine`. Biblioteka: `cef` (tauri-apps/cef-rs), która ma wydania dla CEF 150
  i import tekstur potrzebny wariantowi C. `[S]` Zgodność z CEF budowanym przez OBS: `[W]`;
  jeśli zawiedzie, mały program C++.
- Ten sam `libcef` co w etapie 1, inaczej paczka urośnie dwa razy.
- Osobny katalog profilu: dwa procesy nie mogą dzielić `cache_path`, więc logowanie w doku
  nie przenosi się do źródeł. `[W]`
- UI: menu „Doki”, lista nazwa + URL, zapamiętane położenie, import doków z OBS.
- Piaskownica Chromium włączona (`obs-browser` ją wyłącza `[K]`), tylko `http(s)`.
- **Google blokuje logowanie w przeglądarkach opartych na CEF.** `[S]` YouTube Studio w doku
  może się nie zalogować. Czat z wyskakującego adresu działa zwykle bez logowania. Logowanie
  do kont robić przez przeglądarkę systemową (OAuth), nie przez podmianę user agenta.

## Osobna funkcja: wtyczki OBS wymagające Qt

Cel: zwykłe wtyczki OBS, które używają Qt, działają w RevoStream, a ich interfejs otwiera się
w osobnym oknie Qt danej wtyczki. Interfejs RevoStream zostaje w GPUI i nie zależy od Qt.

Funkcja jest opcjonalna: osobny dodatek z Qt i `revo-qt-host`, przełącznik w ustawieniach
wtyczek, domyślnie wyłączona. Gdy wtyczka wymaga Qt, a dodatku nie ma, program mówi to wprost.

Wtyczki Qt nie da się przenieść do innego procesu: działa tam, gdzie libobs, czyli w `revo-engine`.
Potrzebuje dwóch rzeczy: aplikacji Qt i działającego `obs-frontend-api`.

Zmierzone na OBS 33.0.3: Qt wymagają `obs-browser` (z panelami), `obs-websocket`,
`frontend-tools`, `decklink-output-ui` i `obs-vst`. `obs-websocket` używa 66 funkcji frontendu.

### Budowa
1. Biblioteka C++ `revo-qt-host`: `QApplication`, implementacja `obs_frontend_callbacks`
   (około 100 metod) i tabela wywołań `extern "C"` do Rusta.
2. Ładowana tylko wtedy, gdy włączona wtyczka ma Qt w zależnościach. Bez takich wtyczek silnik
   działa jak dziś.
3. Qt musi działać na głównym wątku (wymóg macOS). Dziś zajmuje go `serve_connection`, więc
   obsługa IPC przechodzi na osobny wątek, a wtyczki Qt ładują się na głównym. **To najbardziej
   ryzykowna zmiana.** `[W]`
4. Jedno okno `QMainWindow` na wtyczkę, z jej dokami (`obs_frontend_add_dock_by_id`) i pozycjami
   menu (`obs_frontend_add_tools_menu_*`). Most wie, czyje one są, bo zapamiętuje, który moduł
   właśnie się ładuje; dodane później trafiają do okna ogólnego. `[W]` Okno otwiera przycisk
   „Otwórz okno” przy wtyczce na liście w RevoStream, a położenie jest zapamiętane.
   `obs_frontend_get_main_window` zwraca wspólne, ukryte okno, bo wtyczki podają je jako rodzica
   swoich okien dialogowych. `[W]`
5. Ta sama wersja Qt 6, z którą budowany jest OBS, dołączona do dodatku (LGPL: osobne biblioteki
   i informacja o licencji).

### Co zadziała

| Poziom | Przykłady | Ocena |
|---|---|---|
| 1. Własne okno lub dok, zdarzenia, sceny | proste doki, `obs-vst` | realne, od tego zacząć |
| 2. Szerokie API frontendu | `obs-websocket` (Stream Deck, piloty) | realne, duża wartość |
| 3. Szukanie elementów okna OBS (`findChild` na oknie głównym) | wtyczki przebudowujące UI | nie wspierać |

Brakujące metody mają zwracać bezpieczne wartości i wpis w logu. `obs-websocket` wywraca się na
pustym wyniku `obs_frontend_get_app_config`, dlatego jest dziś zablokowany; most musi zwracać
prawdziwą konfigurację. Awaria wtyczki nadal zatrzyma silnik, więc zostaje zgoda na każdą wtyczkę.

## Prototypy przed decyzją

1. Źródła na Windows i macOS: budowa bez paneli, dźwięk, akceleracja, kilka stron naraz.
2. Doki: `cef-rs` z CEF od OBS, okno na X11, Wayland, Windows i macOS, polskie znaki i IME.
3. Qt (niezależnie od 1 i 2): `QApplication` na głównym wątku silnika i prosta wtyczka z dokiem, potem `obs-websocket`.

Wynik prototypu 3 nie wstrzymuje wersji 0.6.2.

## Do decyzji

- RevoStream Mobile: osobna aplikacja, pilot czy oba tryby? Czy pilot ma używać protokołu
  `obs-websocket`, czy własnego?
- Czy doki w osobnych oknach wystarczą na 0.7 (ADR-004 mówi o doku w aplikacji)?
- Przeglądarka w każdej paczce czy jako osobny dodatek?
- Czy `obs-websocket` ma pierwszeństwo przed pozostałymi wtyczkami Qt?

## Źródła

- Kod: `obs-studio` 32.1.2 (`fb4d98b`) i 33.0.3, `obs-browser` `ea04212` i `08a0ada`
- https://obsproject.com/blog/obs-studio-33-0-release-notes
- https://gigazine.net/gsc_news/en/20261027-obs-studio-33-0-0-released/
- https://github.com/tauri-apps/cef-rs
- https://docs.rs/crate/cef/latest/source/src/osr_texture_import/mod.rs
- https://developers.googleblog.com/en/guidance-to-developers-affected-by-our-effort-to-block-less-secure-browsers-and-applications/
- https://forums.steinberg.net/t/linux-vst3-and-wayland/201986
