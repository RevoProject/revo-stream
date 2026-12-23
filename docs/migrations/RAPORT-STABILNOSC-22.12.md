# Raport: co naprawić przed wersją stabilną, 22.12.2026

Gałąź `main`, commit bazowy `21e442b`, wersja `0.5.0-pre3`. Uzupełnia
`RAPORT-MAINTENACE-28.11.md`; punkty „Nie objęte” z tamtego raportu nadal obowiązują.

## Metoda

- Sprawdzone w działaniu: Linux (NixOS, X11), wersja debug, prawdziwy `revo-engine` i libobs 33.0.3,
  częściowo także okno aplikacji w Xvfb. Praca odbywała się na kopii kolekcji scen.
- Oznaczenia: `[T]` = sprawdzone w działaniu, `[K]` = wynika z kodu, `[W]` = wniosek do potwierdzenia.
- **Nie sprawdzono:** Windows, macOS, Wayland, zainstalowanych paczek, prawdziwej transmisji,
  wtyczki Move Transition, źródeł przeglądarki, PipeWire i V4L2.
- **Priorytety:** P0 = blokuje wydanie stabilne, P1 = powinno wejść do wydania, P2 = zaraz po nim, P3 = porządki.

**Aktualizacja 23.12.2026:** punkty oznaczone NAPRAWIONE są już w kodzie; sekcja 5 to błędy znalezione przy tej okazji.

## Kolejność prac

| # | Punkt | Priorytet | Skutek |
|---|---|---|---|
| 1 | REL-03 paczki i platformy | P0 | Linux sprawdzony częściowo, Windows i macOS wcale |

---

## 1. Fonty

### FONT-01 [K] Rozmiar i krój bez skutku poza źródłem FreeType — NAPRAWIONE
- **Gdzie:** `backend/sources/helpers.rs` (`apply_source_params`).
- **Problem:** libobs trzyma font w obiekcie `font`. Revo odtwarzało ten obiekt tylko dla `text_ft2_source` i `_v2`.
  Dla innych typów (`text_gdiplus*`, czyli tekst na Windows, Pango, wtyczki) zapisywało płaskie `font_size`,
  którego libobs nie czyta. Edytor po zapisie pokazywał starą wartość.
- **Poprawka:** wspólna obsługa dla wszystkich typów z obiektem `font`; zmiana rozmiaru nie kasuje kroju ani pogrubienia.
- **Czego nie potwierdzono:** na Linuksie objaw **nie wystąpił** ani przed poprawką, ani po niej. Edytor
  zapisywał rozmiar 55→120→125, a Graphic Planner wysokość 120. Poprawka dla Windows ma tylko testy jednostkowe.

### FONT-02 [T] Import kolekcji OBS gubił font — NAPRAWIONE
Tekst wracał do domyślnego kroju i rozmiaru 256. Dodatkowo `text_gdiplus_v2/_v3` były na Linuksie pomijane, a na
Windows `text_gdiplus` zamieniał się w źródło FreeType.

### FONT-03 [K] „+/−” nie działało na pustym polu liczbowym — NAPRAWIONE
Dotyczyło pól bez zapisanej wartości, np. szerokości tekstu.

### FONT-04 [T] Sześć fontów ma jeden rozmiar — NAPRAWIONE
Z 71 wykrytych rodzin rozmiar nie działa dla `Fixed`, `cursor.pcf`, `Noto Color Emoji` i trzech odmian `Unifont`
(wymiary źródła są takie same dla 40 i 120). To fonty bitmapowe, więc lista już ich nie pokazuje. Z 66 pozostałych rodzin rozmiar nie działa dla jednej,
`Unifont CSUR`: ma też wersję skalowalną, ale libobs wybiera bitmapową.

### FONT-05 [T] Planner sprawia wrażenie, że nie działa — NAPRAWIONE
Pola W/H skalują element sceny, a nie font. Bez „Live preview” obraz zmienia się dopiero po „Save”.
„Live preview” jest teraz włączone od początku, poza trwającą transmisją lub nagraniem, a wybór użytkownika zostaje
do zamknięcia programu. Planner pisze, że zmiany nie są zapisane, a przy tekście, że W/H nie zmienia rozmiaru fontu.

---

## 2. Czy ustawienia to makiety?

W większości nie.

- **Źródła [T]:** 47 właściwości w 8 typach (audio Pulse, linia audio, kolor, obraz, pokaz slajdów, media, tekst):
  każda zapisana, odczytana i zachowana po restarcie silnika, bez błędów.
- **Filtry [T]:** 11 rodzajów (5 obrazu, 6 dźwięku): wartości zachowane na żywo i po restarcie.
- **Ustawienia programu [K]:** każdy klucz wideo, audio, nagrywania, streamingu, potwierdzeń, dostępności i skrótów
  ma odbiorcę w kodzie, poza wymienionymi niżej. Sam skutek w pliku nagrania czy strumieniu nie był mierzony.

### SET-01 Opcje bez skutku — NAPRAWIONE w większości

| Opcja | Stan |
|---|---|
| „DEMO mode” | usunięta (zapisywała `demo_mode`, którego nic nie czyta) |
| WHIP URL, WHEP URL | sprostowanie: nie ma ich w interfejsie, to nieużywane pola modelu; WHIP działa przez adres `http(s)` w ustawieniach transmisji [K] |
| Język | zapisuje się, interfejs jest tylko po angielsku; oznaczony jako nieaktywny |
| obs-websocket | celowo wyłączony, pole zostało w modelu ustawień |
| „1920x1080 Preview” w nagłówku | naprawione, pokazuje prawdziwą rozdzielczość [T] |

### SET-02 [T] „Font size” w dostępności działał częściowo — NAPRAWIONE
Skalował tylko tekst dziedziczący rozmiar. Teraz każdy rozmiar tekstu przechodzi przez `theme::text_px`.

### SET-03 [K] Martwe polecenia silnika — USUNIĘTE
`Undo` i `Redo` w `obs_service.rs` zwracały „history not migrated yet”. Historię prowadzi UI.

---

## 3. Błędy

### REL-01 [T] Źródło ALSA blokowało zamknięcie silnika — NAPRAWIONE
- **Przyczyna (stos z gdb):** błąd we wtyczce OBS. `alsa_destroy` niszczy zdarzenie, na które czeka jeszcze wątek
  `_alsa_reopen`, a `obs_shutdown` czeka na `alsa_destroy`. Wczytanie innej kolekcji zawieszało silnik tak samo.
- **Poprawka (`sources/alsa.rs`):** tuż przed zniszczeniem źródło dostaje urządzenie `null`, co kończy ten wątek.
  Drugi wyścig wtyczki (wątek przechwytywania cofa zatrzymanie) omija czekanie, aż nowy wątek zacznie pracować.
  Dodatkowo `obs_shutdown` ma limit 20 s.
- **Sprawdzone:** zamknięcie, usunięcie i import, także przy procesorze obciążonym w całości. Bez zawieszeń.
- **Zostaje:** zgłosić błąd autorom OBS.

### REL-02 [T] Import kolekcji OBS był niepełny — NAPRAWIONE
- Przenoszone są filtry (także wyłączone), listy plików, fonty, grupy, ramki dopasowania oraz głośność, balans,
  opóźnienie i ścieżki dźwięku.
- Czego nie da się przenieść (sceny w scenach, brakujące wtyczki i filtry, globalne urządzenia audio), program wypisuje w oknie.
- Sprawdzone na kolekcji przygotowanej do testu, nie na dużej prawdziwej kolekcji.

### REL-03 (P0) Wydanie nie jest sprawdzone poza komputerem deweloperskim
Z listy w `README.md` pozostają: instalacja paczek na czystym Linuksie, Windows i macOS, przechwytywanie na sprzęcie
z macOS oraz sprawdzenie `WINDOWS_RC_CHECKLIST.md`. Na Windows trzeba przy okazji potwierdzić FONT-01.

**Zrobione 23.12.2026 na Linuksie:**
- Wersja release rozpakowana z `tar.gz` do pustego katalogu, z pustym katalogiem domowym: start, podgląd
  i nagranie 1080p (H.264 i AAC) działają [T]. To paczka z NixOS, więc nie dowodzi działania na innych systemach.
- **RPM nie dało się zainstalować:** wymagał nazw, których nikt nie dostarcza (`libc.so.6(64bit)`, pełne wersje
  plików, debianowe `libbz2.so.1.0`). Naprawione [T].
- **DEB i RPM nie zgłaszały Vulkana,** bez którego program kończy się błędem przy starcie. Naprawione [T].
- Oba formaty zainstalowane w czystych kontenerach Ubuntu 24.04 i Fedora 42, ale z małym programem zastępczym
  w miejscu RevoStream: sprawdza to zależności i skrypt startowy, nie samą aplikację.
- **Paczka złożona lokalnie zawierała katalog `data/` dewelopera** (profil, sceny, wtyczki), na wszystkich trzech
  systemach. Paczek z CI to nie dotyczyło. Naprawione, na Linuksie [T], na Windows i macOS [K].

**Zostaje:** paczki z CI na prawdziwych systemach (Linux z kartą graficzną, Windows, macOS), AppImage,
`verify-gpui-release.sh` na komplecie artefaktów. Bez żadnego sterownika Vulkan program nadal kończy się
błędem widocznym tylko w terminalu.

### REL-04 [T] Zapis scen spłaszczał ustawienia do tekstu — NAPRAWIONE
- **Problem:** obiekty zagnieżdżone inne niż `font` były pomijane, więc wtyczka, która ich używa, traciła je po
  restarcie. Do ustawień źródeł tekstowych trafiały też parametry położenia.
- **Poprawka:** kolekcja ma `"format": 2` i przechowuje pełny JSON z libobs, także dla filtrów. Stary format jest
  odczytywany. Zmiana jednego ustawienia nie nadpisuje zagnieżdżonych.
- Przy okazji: pokaz slajdów w pierwszej wersji (`slideshow`) gubił listę plików po restarcie.
- **Sprawdzone:** zagnieżdżone dane w kolorze, tekście, pokazie slajdów i filtrze po edycji i dwóch restartach.
  Prawdziwej wtyczki z takimi ustawieniami nie było pod ręką.
- **Uwaga:** starsza wersja programu nie odczyta fontów i list z nowego pliku.
- **Zostaje:** cofnięcie usunięcia źródła odtwarza je z parametrów tekstowych, więc bez zagnieżdżonych ustawień [K].

### REL-05 [T] Zalew logu przez ALSA — NAPRAWIONE
Powtarzające się błędy są zapisywane trzy razy, potem raz na 5 minut z liczbą powtórzeń.

### REL-06 [K] Nieprzywrócone źródła były widoczne tylko w logu — NAPRAWIONE
Program wypisuje ich nazwy w oknie.

### REL-07 [T] Filtr wyostrzania po restarcie — NAPRAWIONE
Było gorzej, niż zapisano: po restarcie zmiany tego filtra, a także filtrów z wtyczek, były po cichu pomijane.

### REL-08 Podgląd na procesorze — NAPRAWIONE
Karta w tym komputerze (Quadro K2000, sterownik 470) nie ma `VK_KHR_dynamic_rendering`, więc UI rysuje programowo [T].
Program mówi o tym raz, a potem w ustawieniach przy jakości podglądu [T]. Wymagania są w `README.md`.

### REL-09 [T] Nieudany start OBS był niewidoczny — NAPRAWIONE
Bez działającego OpenGL okno bez końca pokazywało „waiting for first frame”. Teraz pojawia się okno z błędem.

---

## 4. Decyzje i braki funkcji

- Osadzony dok przeglądarki (ADR-004), zasobnik na Windows i macOS, skróty globalne na Wayland, Windows i macOS.
- Usunięcie ścieżki Tauri/Svelte i zależności WebKit, dopiero po REL-03.
- Move Transition: próba z prawdziwą wtyczką oraz `libobs-frontend-api.so.30` w paczkach.
- Dostępność, IME i ekrany o dużej gęstości: niesprawdzone.

---

## 5. Znalezione 23.12.2026, NAPRAWIONE

| Błąd | Skutek |
|---|---|
| Balans, opóźnienie, ścieżki i odsłuch nie były zapisywane ze scenami [T] | po restarcie wracały wartości domyślne |
| Pasek stanu był rysowany tylko w wersji debug [K] | w wydaniu nie było widać błędów silnika ani wyniku cofania |
| Wyniki importu, eksportu i zapisu ustawień były odrzucane [K] | nieudana operacja wyglądała na udaną |
| Import scen zastępował wszystko bez pytania [K] | łatwo było stracić sceny; kopia powstawała, ale nikt o niej nie mówił |
| „Go live” poza oknem przy małej szerokości [T] | brak dostępu do transmisji, np. przy skali UI 150% |
| W trybie Studio podpisy nachodziły na nagłówek [T] | nieczytelny nagłówek |
| Escape nie zamykał miksera, historii, potwierdzeń ani menu; Ctrl+Z nie działał w głównym oknie [T] | obsługa tylko myszą |
| Undo i Redo zawsze wyglądały na aktywne [T] | przyciski bez skutku |
| Przyciski z samą ikoną nie miały nazw [T] | trzeba było zgadywać |
| Przyciski wystawały z okienka „Reset all settings?” [K] | wygląd |

## Minimum dla wersji stabilnej

1. REL-03 zamknięte.
2. Kilkugodzinna próba nagrania i transmisji na każdej wspieranej platformie, na zainstalowanej paczce.
