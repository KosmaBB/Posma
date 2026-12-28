# Archiwum zmian

*[English version →](../en/archive_changelog.md) · [Aktualna wersja →](CHANGELOG.md)*

Starsze wersje, od najnowszej. Przy każdym wydaniu poprzednia wersja przechodzi tu z [listy zmian](CHANGELOG.md).

## 0.4.2 — 2026-12-10

### Poprawki

- Drobna poprawka błędu, przez który przewodnik po aplikacji i pytanie o aktualizacje pojawiały się w tym samym momencie. Teraz pytanie o aktualizacje jest pierwsze, więc zanim przewodnik ruszy, zainstalowane jest wszystko, czego potrzebuje.

### Zmiany

- Lista zmian, polityka bezpieczeństwa, przewodnik dla współtwórców i opis licencji zaśmiecały główny folder repozytorium. Teraz leżą w `docs/` razem z resztą dokumentacji i są częścią strony z dokumentacją.

## 0.4.1 — 2026-12-08

0.4.0 nie została wydana: wszystko poniżej wchodzi w 0.4.1.

### Nowe

- **Aktualizacje w aplikacji.** Ustawienia → Aktualizacje: sprawdzaj przy każdym uruchomieniu, tylko przypominaj (jak dotąd) albo nie sprawdzaj; POSMA raz pyta, co wybierasz. „Sprawdź teraz” działa w każdym trybie. Jedno okno pokazuje, co jest nowsze: samą POSMA każdemu, moduł tylko temu, kto go ma. Przy każdej pozycji widać, jak ważna jest aktualizacja (Udogodnienia, Wydajność, Ważna, Krytyczna), i notki każdej wersji, której jeszcze nie masz. „Zaktualizuj teraz” aktualizuje najpierw moduły, potem POSMA, która uruchamia się ponownie. Wersję można pominąć do wyjścia nowszej, poza Krytyczną, która wraca przy każdym uruchomieniu.
- **Moduły są pobierane.** Instalator zawiera już tylko rdzeń, profil systemu i brokera. Włączenie modułu pobiera jego najnowszą wersję, która działa z Twoją POSMA, wyłączenie kasuje go z dysku. Menedżer haseł, mapa dysków i edytor rozruchu najpierw pytają, czy usunąć też ich dane i ustawienia.
- **Moduły mają własne wersje.** Moduł może dostać poprawkę bez nowej wersji aplikacji. Moduł, który wymaga nowszej POSMA, mówi o tym i instaluje się po aktualizacji aplikacji.
- **Paczka dla Archa i pochodnych** (CachyOS, Manjaro, EndeavourOS): `Posma-Linux-<wersja>.pkg.tar.zst`, instalowana i aktualizowana przez pacmana.
- **Wszystko, co pobrane, jest sprawdzane.** POSMA czyta spis wersji podpisany kluczem POSMA i zatrzymuje plik tylko wtedy, gdy jego rozmiar i SHA-256 zgadzają się ze spisem. Pliki pochodzą z posma.pro, a gdy posma.pro nie odpowiada, z GitHuba. Na Windows i macOS nowa aplikacja jest dodatkowo sprawdzana podpisem; na Linuksie instaluje ją Twój menedżer pakietów (apt, dnf, zypper albo pacman) po jednym pytaniu o hasło.

### Zmiany

- **POSMA łączy się z internetem tylko po to, żeby sprawdzić aktualizacje, jeśli na to pozwolisz, i pobrać to, co włączysz.** Zapytanie pobiera dwa statyczne pliki i nie mówi nic o Tobie ani o Twoim systemie.
- **Pierwsze uruchomienie po aktualizacji z 0.3** pobiera naraz moduły włączone przed aktualizacją.

### Poprawki

- **Broker instaluje tylko POSMA.** Aktualizacja na Linuksie instaluje paczkę tylko wtedy, gdy broker sam znajdzie ją w podpisanym spisie wersji, w wersji nie starszej niż jego własna. Wcześniej broker ufał podanej mu sumie, więc jako root mogła się zainstalować dowolna paczka o nazwie posma.
- **Kopiowania z prawami administratora nie da się przekierować.** Instalacja motywu pulpitu albo rozruchu odrzuca folder podmieniony w trakcie na dowiązanie, pomija dowiązania i nigdy nie kopiuje bitów setuid. Czyszczenie folderu odrzuca ścieżki kończące się na `..`, które mogły opróżnić cały folder.
- **Usunięcie modułu kasuje tylko ten moduł.** Jego nazwa jest sprawdzana ze stałą listą; nazwa w rodzaju `../..` mogła skasować folder danych albo folder domowy.
- **Historia logowań zostaje.** Czyszczenie logów systemu na Linuksie nie kasuje już `wtmp`, `btmp`, `lastlog` ani `faillog`, czyli śladu, kto się logował i komu się nie udało.
- **Okno aplikacji ma politykę bezpieczeństwa treści (CSP)** i nie ładuje niczego spoza aplikacji.
- **Punkty przywracania na Windows.** Windows robi najwyżej jeden dziennie. Druga zmiana tego samego dnia mówi o tym i pyta, zanim pójdzie dalej na wcześniejszym punkcie.
- **Niszczarka i OneDrive.** Niszczarka mówi, gdy wybrane pliki są w OneDrive: nadpisuje kopię na tym komputerze, a nie tę w chmurze ani jej wersje.
- **Pliki tymczasowe.** Kategorie mają nazwy w wybranym języku. Na Windows da się wyczyścić Kosz i więcej pamięci podręcznych aplikacji (moduł 0.1.1).
- **Higiena przeglądarek** znajduje Operę (moduł 0.1.1); **winget** czyta swoją listę w językach, w których nagłówek kolumny ma dwa słowa (moduł 0.1.1).
- **Mniejsze okna.** Najmniejsze okno to 1280 × 720 (było 1600 × 900). Bez czujnika temperatury ekrany główne Gęsto, Kasety i Książeczki ukrywają temperaturę zamiast pokazywać kreskę.

### Znane problemy

- Na Linuksie bez apt, dnf, zyppera i pacmana (Void, Gentoo, NixOS i inne) POSMA zamiast aktualizować się sama otwiera stronę wydań.
- Instalatory nie są podpisane, więc Windows SmartScreen i macOS Gatekeeper ostrzegają przed pierwszym uruchomieniem.
- Funkcje dla Windows oraz aktualizacja na Windows i macOS nie były jeszcze uruchamiane na prawdziwym sprzęcie.

## 0.3.1 — 2026-11-29

### Nowe

- **Przypomnienie o aktualizacji.** POSMA nadal nigdy nie łączy się z internetem. Co 30 dni (co 7 przy częstych przypomnieniach) przypomina, żeby sprawdzić nową wersję, a przycisk otwiera stronę wydań w przeglądarce. W Ustawieniach widać zainstalowaną wersję i ten sam przycisk.
- **Pierwsze uruchomienie.** Najpierw osobny ekran wyboru języka, potem wygląd i świat. Przy wyborze modułów są szybkie zestawy: wszystkie, po jednym na folder i te, które zwalniają miejsce.
- **WinSxS.** Magazyn składników na wykresie: rzeczywisty rozmiar, ile da się odzyskać, liczba pakietów do usunięcia, czy czyszczenie jest zalecane i kiedy było ostatnie. Po czyszczeniu magazyn jest sprawdzany ponownie i widać, ile miejsca zwolniono. Surowy raport DISM jest pod jednym kliknięciem.
- **winget.** Aplikacje aktualizują się po jednej. Pasek stanu pokazuje, która jest aktualizowana i ile zostało, a każda zaktualizowana od razu znika z listy.
- **Odinstalowywanie na Windows.** Programy pochodzą z tej samej listy, którą pokazują Ustawienia Windows, i są usuwane przez winget: zainstalowane dla wszystkich z uprawnieniami administratora, zainstalowane dla Twojego konta bez nich. Pozostałości są szukane w AppData, tylko w folderach nazwanych dokładnie jak program.
- **Resetowanie sejfu.** „Resetuj sejf” usuwa sejf i jego klucz, żeby założyć nowy, także z ekranu odblokowania, gdy nie pamiętasz PIN-u.
- **Pliki tymczasowe.** Zaznaczanie zbiorcze: wszystko, tylko bezpieczne kategorie, nic albo cała grupa. Gdy zaznaczenie obejmuje kategorie domyślnie pomijane, potwierdzenie wymienia je z nazwy.
- **Duplikaty.** W każdej grupie zostaw najnowszą kopię, najstarszą albo tę z najkrótszą ścieżką; przy wersjach najnowszą albo najstarszą. Wszystkie grupy albo żadna jednym kliknięciem. Przy każdej kopii widać datę modyfikacji.

### Znane problemy

- Instalatory nie są podpisane, więc Windows SmartScreen i macOS Gatekeeper ostrzegają przed pierwszym uruchomieniem.
- Nowe funkcje dla Windows nie były jeszcze uruchamiane na prawdziwym sprzęcie z Windows.

## 0.3.0 — 2026-11-26

Pierwsze wydanie testowe: instalatory dla Windows, macOS i Linuksa (.deb, .rpm).
