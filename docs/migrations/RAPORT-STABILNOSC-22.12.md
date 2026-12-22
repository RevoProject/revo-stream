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

## Kolejność prac

| # | Punkt | Priorytet | Skutek |
|---|---|---|---|
| 1 | REL-01 ALSA | P0 | silnik nie kończy pracy i zostaje w tle |
| 2 | REL-02 import z OBS | P0 | po cichu znikają filtry i listy plików |
| 3 | REL-03 paczki i platformy | P0 | nikt nie sprawdził zainstalowanych artefaktów |
| 4 | REL-04 zapis ustawień wtyczek | P1 | gubione są zagnieżdżone ustawienia |
| 5 | SET-01, SET-02 | P1 | opcje, które nic albo prawie nic nie robią |
| 6 | REL-05 pętla błędów ALSA | P1 | log zasypany tym samym błędem |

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

### FONT-04 (P2) [T] Sześć fontów ma jeden rozmiar
Z 71 wykrytych rodzin rozmiar nie działa dla `Fixed`, `cursor.pcf`, `Noto Color Emoji` i trzech odmian `Unifont`
(wymiary źródła są takie same dla 40 i 120). To fonty bitmapowe. **Propozycja:** ukryć je na liście albo oznaczyć.

### FONT-05 (P2) [T] Planner sprawia wrażenie, że nie działa
Pola W/H skalują element sceny, a nie font. Bez „Live preview” obraz zmienia się dopiero po „Save”.
**Propozycja:** włączyć „Live preview” domyślnie albo pokazać informację o niezapisanych zmianach.

---

## 2. Czy ustawienia to makiety?

W większości nie.

- **Źródła [T]:** 47 właściwości w 8 typach (audio Pulse, linia audio, kolor, obraz, pokaz slajdów, media, tekst):
  każda zapisana, odczytana i zachowana po restarcie silnika, bez błędów.
- **Filtry [T]:** 11 rodzajów (5 obrazu, 6 dźwięku): wartości zachowane na żywo i po restarcie.
- **Ustawienia programu [K]:** każdy klucz wideo, audio, nagrywania, streamingu, potwierdzeń, dostępności i skrótów
  ma odbiorcę w kodzie, poza wymienionymi niżej. Sam skutek w pliku nagrania czy strumieniu nie był mierzony.

### SET-01 (P1) Opcje bez skutku

| Opcja | Stan |
|---|---|
| „DEMO mode” | zapisuje `demo_mode`, którego nic nie czyta |
| WHIP URL, WHEP URL | tylko zapis oraz eksport/import profilu, żadne wyjście ich nie używa |
| Język | zapisuje się, interfejs jest tylko po angielsku; oznaczony jako nieaktywny |
| obs-websocket | celowo wyłączony, pole zostało w modelu ustawień |
| „1920x1080 Preview” w nagłówku | napis na stałe; przy płótnie 1280x720 jest nieprawdziwy [T] |

**Propozycja:** usunąć albo oznaczyć jako nieaktywne DEMO, WHIP i WHEP, a w nagłówku pokazać prawdziwą rozdzielczość.

### SET-02 (P1) [K] „Font size” w dostępności działa częściowo
Skaluje tylko tekst dziedziczący rozmiar. 172 miejsca w `crates/revo-gpui` mają rozmiar wpisany na stałe.
„UI scale” działa inną drogą. **Propozycja:** wspólna skala w motywie albo usunięcie opcji na rzecz „UI scale”.

### SET-03 (P3) [K] Martwe polecenia silnika
`Undo` i `Redo` w `obs_service.rs` zwracają „history not migrated yet”. Historię prowadzi UI, więc to pozostałość.

---

## 3. Błędy

### REL-01 (P0) [T] Źródło ALSA blokuje zamknięcie silnika
- **Odtworzenie:** dodać `alsa_input_capture`, gdy urządzenie się nie otwiera, i zamknąć program. Silnik żyje po 30 s;
  inne sprawdzone typy zamykają się w 0,3 s. Silnik osierocony po zamknięciu UI działał ponad 4 minuty i zużywał ok. 56% rdzenia.
- **Przyczyna (stos z gdb):** błąd we wtyczce OBS. `alsa_destroy` niszczy zdarzenie, na które czeka jeszcze wątek
  `_alsa_reopen`, a `obs_shutdown` czeka na `alsa_destroy`.
- **Zakres:** normalne wyjście kończy się zabiciem silnika po 40 s. Wczytanie innej kolekcji też czeka na tę samą
  kolejkę, więc może zawiesić silnik na stałe [W].
- **Propozycja:** poprawka wtyczki w dostarczanym OBS i zgłoszenie jej autorom; w silniku limit czasu na samo
  sprzątanie, liczony dopiero po zamknięciu nagrania.

### REL-02 (P0) Import kolekcji OBS jest niepełny
- Filtry źródeł znikają [T]: OBS trzyma je przy źródle jako `id` i `settings`, a import szuka ich przy elemencie sceny jako `kind` i `params`.
- Lista plików pokazu slajdów znika [T], bo import pomija tablice.
- **Propozycja:** wczytać oba formaty i wypisać użytkownikowi, czego nie udało się przenieść.

### REL-03 (P0) Wydanie nie jest sprawdzone poza komputerem deweloperskim
Z listy w `README.md` pozostają: instalacja paczek na czystym Linuksie, Windows i macOS, przechwytywanie na sprzęcie
z macOS oraz sprawdzenie `WINDOWS_RC_CHECKLIST.md`. Na Windows trzeba przy okazji potwierdzić FONT-01.

### REL-04 (P1) [K] Zapis scen spłaszcza ustawienia do tekstu
Obiekty zagnieżdżone inne niż `font` są pomijane, więc wtyczka, która ich używa, traci je po restarcie.
Do ustawień źródeł tekstowych trafiają też parametry położenia (`pos_x`, `scale_x`, `crop_*`).
**Propozycja:** zapisywać pełny JSON z `obs_data_get_json`, a stary format tylko odczytywać.

### REL-05 (P1) [T] Zalew logu przez ALSA
Przy nieotwierającym się urządzeniu `snd_pcm_hw_params failed` powtarza się bez końca. **Propozycja:** ograniczyć
powtórzenia w logu i pokazać przy źródle „urządzenie niedostępne”.

### REL-06 (P2) [T] Nieprzywrócone źródła są widoczne tylko w logu
Na kopii kolekcji nie wróciły 2 źródła; oryginał został zachowany jako `*.unrestored-*`. Jednym jest
prawdopodobnie źródło z wtyczki `obs_dvd_screensaver`, której kopia nie miała [W]; drugiego nie ustalono.
**Propozycja:** okno z nazwami i brakującą wtyczką.

### REL-07 (P2) [T] Rodzaj filtra wyostrzania zmienia nazwę po restarcie
`sharpness` wraca jako `sharpness_filter_v2`, bo mapowanie nie zna wersji `_v2`. Wartości są zachowane.

### REL-08 (P2) Podgląd na procesorze
Karta w tym komputerze (Quadro K2000, sterownik 470) nie ma `VK_KHR_dynamic_rendering`, więc UI rysuje programowo [T].
**Propozycja:** komunikat o tym w programie i minimalne wymagania w dokumentacji.

---

## 4. Decyzje i braki funkcji

- Osadzony dok przeglądarki (ADR-004), zasobnik na Windows i macOS, skróty globalne na Wayland, Windows i macOS.
- Usunięcie ścieżki Tauri/Svelte i zależności WebKit, dopiero po REL-03.
- Move Transition: próba z prawdziwą wtyczką oraz `libobs-frontend-api.so.30` w paczkach.
- Dostępność, IME i ekrany o dużej gęstości: niesprawdzone.

## Minimum dla wersji stabilnej

1. REL-01, REL-02 i REL-03 zamknięte.
2. Opcje bez skutku z SET-01 usunięte albo oznaczone.
3. Kilkugodzinna próba nagrania i transmisji na każdej wspieranej platformie, na zainstalowanej paczce.
