// Help texts of the rules editors, labels of the watcher workflow view, and the watcher labels
// of Spanish, German and Russian. Merged over the other dictionaries by i18n.svelte.js.
// Lines starting with "•" are shown as a list (the text keeps its line breaks).
export const HELP_DICT = {
  fr: {
    wf_start_log: 'À chaque ligne de log',
    wf_start_hint_log:
      "Chaque chemin vers une action est une règle (les conditions du chemin sont liées par ET). Chaque ligne de log est testée avec les règles de haut en bas. Les réglages (strikes, durée, mots-clés) sont dans le bloc d'action.",
    wf_err_watch_action: 'Action inconnue : pause, stop ou addtags.',
    wf_err_strikes: 'Strikes : un nombre entier supérieur à 0.',
    wf_err_duration:
      'Durée invalide : 3600, 90s, 30min, 2h, 1h30, 1d (0 interdit sauf pour duration).',
    wf_err_words: 'Mots-clés : pas de guillemet ni de barre verticale (séparez par /).',
    help_toggle: 'Aide',
    help_ex: 'Exemples',
    help_how_t: 'Principe',
    help_cond_t: 'Conditions',
    help_act_t: 'Actions',
    help_opt_t: 'Réglages de chaque règle',
    help_view_t: 'Les trois vues',
    help_r_how:
      "Chaque ligne est une règle : condition | action | paramètres. À chaque cycle, le daemon passe les règles de haut en bas sur chaque instance et lance l'action quand la condition est vraie. Une action n'est jouée que si elle a un sens pour l'état de l'instance (start sur une instance arrêtée, pause sur une instance en cours…). Les lignes qui commencent par # sont des commentaires.",
    help_r_cond:
      "• champ = valeur, !=, <, <=, >, >= : comparaison (texte ou nombre)\n• champ ~ texte : contient, sans tenir compte de la casse\n• tags = X ou tags != X : l'instance a (ou n'a pas) le tag X\n• champ = true / false / null : booléen\n• champ > default_config.clé : compare avec un réglage par défaut\n• champ: 1.8 - 2.4 : la valeur dépasse un seuil tiré au hasard dans l'intervalle, conservé jusqu'à ce qu'une action réussisse\n• AND, OR, NOT et parenthèses ; guillemets pour une valeur avec des espaces",
    help_r_act:
      "• start, stop, pause, resume : sans paramètre\n• addtags, removetags : tags séparés par des virgules\n• update : réglage = valeur (config.upload_rate = 0, ou = default_config.upload_rate)\n• delete : instance, watchfile et/ou archive, séparés par des virgules (archive copie le .torrent dans le dossier d'archives)\nAttention : delete est définitif.",
    help_r_view:
      "Liste : une carte par règle. Workflow : des blocs reliés, pratique pour tester visuellement des combinaisons ; chaque chemin du départ jusqu'à une action est une règle, lues de haut en bas. Texte : le fichier tel quel. Enregistrer après une modification dans le workflow ne conserve pas les commentaires (#).",
    help_w_how:
      "Le watcher lit les logs du daemon. Chaque ligne de log est testée avec chaque règle, de haut en bas. Format d'une ligne : condition | action | tags | réglages. Vous pouvez écrire autant de règles que vous voulez, chacune avec ses propres réglages. Une règle compte un strike à chaque détection (même erreur, même torrent) ; au nombre de strikes voulu, l'action est lancée, puis annulée à la fin de sa durée. Tant qu'un pause ou un stop est actif sur un torrent, ses logs ne sont plus comptés ; addtags ne bloque rien : les autres règles continuent de compter, et la même règle attend que ses tags soient retirés.",
    help_w_cond:
      'Champs : log.message, log.error, log.level (en majuscules : WARN, ERROR…), log.torrent, log.announcing (vrai pendant une annonce), puis ceux du torrent (tags, stats.state…).\n• ~ : contient, sans tenir compte de la casse\n• = et != : égal, différent\n• AND, OR, NOT et parenthèses ; guillemets pour un mot ou une phrase avec des espaces',
    help_w_act:
      "• pause : met le torrent en pause, puis le relance (resume) à la fin\n• stop : arrête le torrent, puis le démarre (start) à la fin\n• addtags : ajoute les tags (obligatoires), retirés à la fin\nTags séparés par des virgules ; {time} devient l'heure de l'action (ex. 1h05). Sans tags, pause et stop ajoutent « Err {time} ».",
    help_w_opt:
      '• strikes=3 : détections avant l\'action\n• window=1h : sans détection pendant ce délai, les strikes sont oubliés\n• duration=1h : durée de l\'action avant son annulation ; 0 = définitif\n• announce=130 : durée pendant laquelle log.announcing reste vrai après une annonce\n• announce_on=announcing : mots (lignes INFO) qui ouvrent une annonce, séparés par /\n• reset_on=complete/successfully : mots (lignes INFO) qui effacent les strikes de la règle\n"" désactive les mots-clés. Durées : 3600, 90s, 30min, 2h, 1h30, 1d. Une option absente prend sa valeur par défaut.',
    help_w_view:
      "Liste : une carte par règle. Workflow : testez visuellement vos combinaisons ; chaque chemin du départ jusqu'à une action est une règle, et les réglages se trouvent dans le bloc d'action. Texte : le fichier tel quel. Enregistrer après une modification dans le workflow ne conserve pas les commentaires (#).",
  },
  en: {
    wf_start_log: 'On each log line',
    wf_start_hint_log:
      'Each path to an action is a rule (the conditions on the path are joined by AND). Every log line is tested against the rules from top to bottom. The settings (strikes, duration, keywords) are in the action block.',
    wf_err_watch_action: 'Unknown action: pause, stop or addtags.',
    wf_err_strikes: 'Strikes: a whole number above 0.',
    wf_err_duration:
      'Invalid duration: 3600, 90s, 30min, 2h, 1h30, 1d (0 is only allowed for duration).',
    wf_err_words: 'Keywords: no quote or vertical bar (separate words with /).',
    help_toggle: 'Help',
    help_ex: 'Examples',
    help_how_t: 'How it works',
    help_cond_t: 'Conditions',
    help_act_t: 'Actions',
    help_opt_t: 'Settings of each rule',
    help_view_t: 'The three views',
    help_r_how:
      'Each line is a rule: condition | action | parameters. On every cycle the daemon goes through the rules from top to bottom for each instance and runs the action when the condition is true. An action only runs if it makes sense for the state of the instance (start on a stopped instance, pause on a running one…). Lines starting with # are comments.',
    help_r_cond:
      '• field = value, !=, <, <=, >, >= : comparison (text or number)\n• field ~ text : contains, ignoring case\n• tags = X or tags != X : the instance has (or does not have) the tag X\n• field = true / false / null : boolean\n• field > default_config.key : compares with a default setting\n• field: 1.8 - 2.4 : the value is above a threshold drawn at random in the range, kept until an action succeeds\n• AND, OR, NOT and parentheses; quotes for a value with spaces',
    help_r_act:
      '• start, stop, pause, resume : no parameter\n• addtags, removetags : tags separated by commas\n• update : setting = value (config.upload_rate = 0, or = default_config.upload_rate)\n• delete : instance, watchfile and/or archive, separated by commas (archive copies the .torrent to the archive folder)\nCareful: delete is permanent.',
    help_r_view:
      'List: one card per rule. Workflow: linked blocks, handy to try combinations visually; each path from the start to an action is a rule, read from top to bottom. Text: the file as it is. Saving after a change made in the workflow does not keep the comments (#).',
    help_w_how:
      'The watcher reads the daemon logs. Every log line is tested against each rule, from top to bottom. Format of a line: condition | action | tags | settings. You can write as many rules as you like, each with its own settings. A rule counts a strike for each detection (same error, same torrent); at the chosen number of strikes the action runs, then is undone when its duration is over. While a pause or a stop is active on a torrent, its logs are no longer counted; addtags blocks nothing: the other rules keep counting, and the same rule waits until its tags are removed.',
    help_w_cond:
      'Fields: log.message, log.error, log.level (upper case: WARN, ERROR…), log.torrent, log.announcing (true during an announce), then those of the torrent (tags, stats.state…).\n• ~ : contains, ignoring case\n• = and != : equal, different\n• AND, OR, NOT and parentheses; quotes for a word or sentence with spaces',
    help_w_act:
      '• pause : pauses the torrent, then resumes it at the end\n• stop : stops the torrent, then starts it at the end\n• addtags : adds the tags (required), removed at the end\nTags are separated by commas; {time} becomes the time of the action (e.g. 1h05). Without tags, pause and stop add "Err {time}".',
    help_w_opt:
      '• strikes=3 : detections before the action\n• window=1h : with no detection for this time, the strikes are forgotten\n• duration=1h : how long the action lasts before it is undone; 0 = for good\n• announce=130 : how long log.announcing stays true after an announce\n• announce_on=announcing : words (INFO lines) that open an announce, separated by /\n• reset_on=complete/successfully : words (INFO lines) that clear the strikes of the rule\n"" turns the keywords off. Durations: 3600, 90s, 30min, 2h, 1h30, 1d. A missing option takes its default value.',
    help_w_view:
      'List: one card per rule. Workflow: try your combinations visually; each path from the start to an action is a rule, and the settings are in the action block. Text: the file as it is. Saving after a change made in the workflow does not keep the comments (#).',
  },
  es: {
    wr_title: 'Reglas del watcher',
    wr_desc:
      'Detección en los logs ➔ número de strikes dentro de una ventana ➔ acción temporizada. La acción se deshace al terminar la duración (resume, start, tags retirados).',
    wr_raw_hint:
      'Formato: condición | pause, stop o addtags | tags | strikes=3 window=1h duration=30min announce=130 announce_on=announcing reset_on=complete/successfully (ajustes propios de cada regla; duration=0: definitivo; "": palabras clave desactivadas)',
    wr_empty: 'Ninguna regla: el watcher observa sin actuar.',
    wr_detect: 'Detección',
    wr_contains: 'contiene',
    wr_ph_text: 'palabra o frase',
    wr_strikes: 'Strikes',
    wr_within: 'en',
    wr_strikes_hint: 'Detecciones antes de la acción',
    wr_window_hint: 'Los strikes se olvidan tras este tiempo sin detección: 3600, 30min, 1h, 1h30',
    wr_ph_tags: 'tag1, tag2',
    wr_tags_hint: 'Tags puestos al torrent, separados por comas. {time} = hora de la acción',
    wr_for: 'durante',
    wr_duration_hint: 'Duración de la acción antes de deshacerla: 3600, 30min, 1h. 0 = definitivo',
    wr_announce: 'anuncio',
    wr_announce_hint:
      'Tiempo durante el cual log.announcing sigue siendo verdadero tras "announcing" (filtra los errores fuera de un anuncio): 130, 2min',
    wr_keywords: 'Palabras clave (líneas INFO)',
    wr_announce_on: 'anuncio',
    wr_reset_on: 'reinicio',
    wr_none: 'ninguna',
    wr_announce_on_hint:
      'Palabras que abren un anuncio (log.announcing). Separadas por /, p. ej. announcing. Vacío: desactivado',
    wr_reset_on_hint:
      'Palabras de un anuncio correcto que borran los strikes de la regla. Separadas por /, p. ej. complete/successfully. Vacío: desactivado',
    wr_save: 'Guardar reglas del watcher',
    wr_saved: 'Reglas del watcher guardadas y aplicadas.',
    wr_saved_problems: 'Reglas guardadas, {n} línea(s) ignorada(s): consulte los errores.',
    wr_status_stopped: 'Detenido',
    wr_status_tagged: 'Etiquetado',
    wf_start_log: 'En cada línea de log',
    wf_start_hint_log:
      'Cada camino hasta una acción es una regla (las condiciones del camino se unen con AND). Cada línea de log se prueba con las reglas de arriba abajo. Los ajustes (strikes, duración, palabras clave) están en el bloque de acción.',
    wf_err_watch_action: 'Acción desconocida: pause, stop o addtags.',
    wf_err_strikes: 'Strikes: un número entero mayor que 0.',
    wf_err_duration:
      'Duración no válida: 3600, 90s, 30min, 2h, 1h30, 1d (0 solo se admite en duration).',
    wf_err_words: 'Palabras clave: sin comillas ni barra vertical (sepárelas con /).',
    help_toggle: 'Ayuda',
    help_ex: 'Ejemplos',
    help_how_t: 'Funcionamiento',
    help_cond_t: 'Condiciones',
    help_act_t: 'Acciones',
    help_opt_t: 'Ajustes de cada regla',
    help_view_t: 'Las tres vistas',
    help_r_how:
      'Cada línea es una regla: condición | acción | parámetros. En cada ciclo el daemon recorre las reglas de arriba abajo para cada instancia y ejecuta la acción cuando la condición es verdadera. Una acción solo se ejecuta si tiene sentido para el estado de la instancia (start en una instancia detenida, pause en una en marcha…). Las líneas que empiezan por # son comentarios.',
    help_r_cond:
      '• campo = valor, !=, <, <=, >, >= : comparación (texto o número)\n• campo ~ texto : contiene, sin distinguir mayúsculas\n• tags = X o tags != X : la instancia tiene (o no tiene) el tag X\n• campo = true / false / null : booleano\n• campo > default_config.clave : compara con un ajuste por defecto\n• campo: 1.8 - 2.4 : el valor supera un umbral sorteado en el intervalo, que se conserva hasta que una acción tiene éxito\n• AND, OR, NOT y paréntesis; comillas para un valor con espacios',
    help_r_act:
      '• start, stop, pause, resume : sin parámetro\n• addtags, removetags : tags separados por comas\n• update : ajuste = valor (config.upload_rate = 0, o = default_config.upload_rate)\n• delete : instance, watchfile y/o archive, separados por comas (archive copia el .torrent a la carpeta de archivo)\nCuidado: delete es definitivo.',
    help_r_view:
      'Lista: una tarjeta por regla. Workflow: bloques enlazados, útil para probar combinaciones visualmente; cada camino desde el inicio hasta una acción es una regla, leídas de arriba abajo. Texto: el archivo tal cual. Guardar tras un cambio hecho en el workflow no conserva los comentarios (#).',
    help_w_how:
      'El watcher lee los logs del daemon. Cada línea de log se prueba con cada regla, de arriba abajo. Formato de una línea: condición | acción | tags | ajustes. Puede escribir tantas reglas como quiera, cada una con sus propios ajustes. Una regla cuenta un strike en cada detección (mismo error, mismo torrent); al llegar al número de strikes elegido se ejecuta la acción y se deshace al terminar su duración. Mientras un pause o un stop está activo en un torrent, sus logs dejan de contarse; addtags no bloquea nada: las demás reglas siguen contando y la misma regla espera a que se retiren sus tags.',
    help_w_cond:
      'Campos: log.message, log.error, log.level (en mayúsculas: WARN, ERROR…), log.torrent, log.announcing (verdadero durante un anuncio), y después los del torrent (tags, stats.state…).\n• ~ : contiene, sin distinguir mayúsculas\n• = y != : igual, distinto\n• AND, OR, NOT y paréntesis; comillas para una palabra o frase con espacios',
    help_w_act:
      '• pause : pone el torrent en pausa y lo reanuda (resume) al final\n• stop : detiene el torrent y lo inicia (start) al final\n• addtags : añade los tags (obligatorios), retirados al final\nTags separados por comas; {time} se convierte en la hora de la acción (p. ej. 1h05). Sin tags, pause y stop añaden "Err {time}".',
    help_w_opt:
      '• strikes=3 : detecciones antes de la acción\n• window=1h : sin detección durante este tiempo, los strikes se olvidan\n• duration=1h : duración de la acción antes de deshacerla; 0 = definitivo\n• announce=130 : tiempo durante el cual log.announcing sigue siendo verdadero tras un anuncio\n• announce_on=announcing : palabras (líneas INFO) que abren un anuncio, separadas por /\n• reset_on=complete/successfully : palabras (líneas INFO) que borran los strikes de la regla\n"" desactiva las palabras clave. Duraciones: 3600, 90s, 30min, 2h, 1h30, 1d. Una opción ausente toma su valor por defecto.',
    help_w_view:
      'Lista: una tarjeta por regla. Workflow: pruebe sus combinaciones visualmente; cada camino desde el inicio hasta una acción es una regla y los ajustes están en el bloque de acción. Texto: el archivo tal cual. Guardar tras un cambio hecho en el workflow no conserva los comentarios (#).',
  },
  de: {
    wr_title: 'Watcher-Regeln',
    wr_desc:
      'Erkennung in den Logs ➔ Anzahl Strikes innerhalb eines Zeitfensters ➔ zeitlich begrenzte Aktion. Die Aktion wird nach Ablauf der Dauer rückgängig gemacht (resume, start, Tags entfernt).',
    wr_raw_hint:
      'Format: Bedingung | pause, stop oder addtags | Tags | strikes=3 window=1h duration=30min announce=130 announce_on=announcing reset_on=complete/successfully (eigene Einstellungen je Regel; duration=0: dauerhaft; "": Schlüsselwörter aus)',
    wr_empty: 'Keine Regel: der Watcher beobachtet nur.',
    wr_detect: 'Erkennung',
    wr_contains: 'enthält',
    wr_ph_text: 'Wort oder Satz',
    wr_strikes: 'Strikes',
    wr_within: 'innerhalb',
    wr_strikes_hint: 'Erkennungen vor der Aktion',
    wr_window_hint:
      'Strikes werden nach dieser Zeit ohne Erkennung vergessen: 3600, 30min, 1h, 1h30',
    wr_ph_tags: 'tag1, tag2',
    wr_tags_hint: 'Tags für den Torrent, durch Kommas getrennt. {time} = Uhrzeit der Aktion',
    wr_for: 'für',
    wr_duration_hint:
      'Wie lange die Aktion dauert, bevor sie rückgängig gemacht wird: 3600, 30min, 1h. 0 = dauerhaft',
    wr_announce: 'Announce',
    wr_announce_hint:
      'Wie lange log.announcing nach "announcing" wahr bleibt (filtert Fehler außerhalb eines Announce): 130, 2min',
    wr_keywords: 'Schlüsselwörter (INFO-Zeilen)',
    wr_announce_on: 'Announce',
    wr_reset_on: 'Reset',
    wr_none: 'keine',
    wr_announce_on_hint:
      'Wörter, die einen Announce öffnen (log.announcing). Mit / getrennt, z. B. announcing. Leer: aus',
    wr_reset_on_hint:
      'Wörter eines erfolgreichen Announce, die die Strikes der Regel löschen. Mit / getrennt, z. B. complete/successfully. Leer: aus',
    wr_save: 'Watcher-Regeln speichern',
    wr_saved: 'Watcher-Regeln gespeichert und angewendet.',
    wr_saved_problems: 'Regeln gespeichert, {n} Zeile(n) übersprungen: siehe Fehler.',
    wr_status_stopped: 'Gestoppt',
    wr_status_tagged: 'Getaggt',
    wf_start_log: 'Bei jeder Logzeile',
    wf_start_hint_log:
      'Jeder Pfad zu einer Aktion ist eine Regel (die Bedingungen des Pfads sind mit AND verknüpft). Jede Logzeile wird von oben nach unten gegen die Regeln geprüft. Die Einstellungen (Strikes, Dauer, Schlüsselwörter) stehen im Aktionsblock.',
    wf_err_watch_action: 'Unbekannte Aktion: pause, stop oder addtags.',
    wf_err_strikes: 'Strikes: eine ganze Zahl größer als 0.',
    wf_err_duration:
      'Ungültige Dauer: 3600, 90s, 30min, 2h, 1h30, 1d (0 nur bei duration erlaubt).',
    wf_err_words:
      'Schlüsselwörter: keine Anführungszeichen oder senkrechten Striche (mit / trennen).',
    help_toggle: 'Hilfe',
    help_ex: 'Beispiele',
    help_how_t: 'Funktionsweise',
    help_cond_t: 'Bedingungen',
    help_act_t: 'Aktionen',
    help_opt_t: 'Einstellungen jeder Regel',
    help_view_t: 'Die drei Ansichten',
    help_r_how:
      'Jede Zeile ist eine Regel: Bedingung | Aktion | Parameter. In jedem Zyklus geht der Daemon die Regeln für jede Instanz von oben nach unten durch und führt die Aktion aus, wenn die Bedingung zutrifft. Eine Aktion läuft nur, wenn sie zum Zustand der Instanz passt (start bei einer gestoppten, pause bei einer laufenden Instanz…). Zeilen mit # am Anfang sind Kommentare.',
    help_r_cond:
      '• Feld = Wert, !=, <, <=, >, >= : Vergleich (Text oder Zahl)\n• Feld ~ Text : enthält, ohne Beachtung der Groß-/Kleinschreibung\n• tags = X oder tags != X : die Instanz hat (oder hat nicht) den Tag X\n• Feld = true / false / null : Wahrheitswert\n• Feld > default_config.Schlüssel : Vergleich mit einer Standardeinstellung\n• Feld: 1.8 - 2.4 : der Wert liegt über einer zufällig im Bereich gezogenen Schwelle, die bis zu einer erfolgreichen Aktion erhalten bleibt\n• AND, OR, NOT und Klammern; Anführungszeichen für Werte mit Leerzeichen',
    help_r_act:
      '• start, stop, pause, resume : ohne Parameter\n• addtags, removetags : Tags, durch Kommas getrennt\n• update : Einstellung = Wert (config.upload_rate = 0, oder = default_config.upload_rate)\n• delete : instance, watchfile und/oder archive, durch Kommas getrennt (archive kopiert die .torrent-Datei in den Archivordner)\nAchtung: delete ist endgültig.',
    help_r_view:
      'Liste: eine Karte pro Regel. Workflow: verbundene Blöcke, praktisch, um Kombinationen visuell zu testen; jeder Pfad vom Start zu einer Aktion ist eine Regel, von oben nach unten gelesen. Text: die Datei unverändert. Beim Speichern nach einer Änderung im Workflow gehen die Kommentare (#) verloren.',
    help_w_how:
      'Der Watcher liest die Logs des Daemons. Jede Logzeile wird von oben nach unten gegen jede Regel geprüft. Format einer Zeile: Bedingung | Aktion | Tags | Einstellungen. Sie können beliebig viele Regeln schreiben, jede mit eigenen Einstellungen. Eine Regel zählt bei jeder Erkennung (gleicher Fehler, gleicher Torrent) einen Strike; bei der gewählten Anzahl läuft die Aktion und wird nach Ablauf ihrer Dauer rückgängig gemacht. Solange ein pause oder stop für einen Torrent aktiv ist, werden seine Logs nicht mehr gezählt; addtags blockiert nichts: die anderen Regeln zählen weiter, und dieselbe Regel wartet, bis ihre Tags entfernt sind.',
    help_w_cond:
      'Felder: log.message, log.error, log.level (Großbuchstaben: WARN, ERROR…), log.torrent, log.announcing (wahr während eines Announce), danach die des Torrents (tags, stats.state…).\n• ~ : enthält, ohne Beachtung der Groß-/Kleinschreibung\n• = und != : gleich, ungleich\n• AND, OR, NOT und Klammern; Anführungszeichen für Wörter oder Sätze mit Leerzeichen',
    help_w_act:
      '• pause : pausiert den Torrent und setzt ihn am Ende fort (resume)\n• stop : stoppt den Torrent und startet ihn am Ende (start)\n• addtags : fügt die Tags hinzu (erforderlich), am Ende entfernt\nTags durch Kommas getrennt; {time} wird zur Uhrzeit der Aktion (z. B. 1h05). Ohne Tags fügen pause und stop "Err {time}" hinzu.',
    help_w_opt:
      '• strikes=3 : Erkennungen vor der Aktion\n• window=1h : ohne Erkennung in dieser Zeit werden die Strikes vergessen\n• duration=1h : Dauer der Aktion bis zur Rücknahme; 0 = dauerhaft\n• announce=130 : wie lange log.announcing nach einem Announce wahr bleibt\n• announce_on=announcing : Wörter (INFO-Zeilen), die einen Announce öffnen, mit / getrennt\n• reset_on=complete/successfully : Wörter (INFO-Zeilen), die die Strikes der Regel löschen\n"" schaltet die Schlüsselwörter aus. Dauern: 3600, 90s, 30min, 2h, 1h30, 1d. Eine fehlende Option nimmt ihren Standardwert.',
    help_w_view:
      'Liste: eine Karte pro Regel. Workflow: Kombinationen visuell testen; jeder Pfad vom Start zu einer Aktion ist eine Regel, die Einstellungen stehen im Aktionsblock. Text: die Datei unverändert. Beim Speichern nach einer Änderung im Workflow gehen die Kommentare (#) verloren.',
  },
  ru: {
    wr_title: 'Правила watcher',
    wr_desc:
      'Обнаружение в логах ➔ число срабатываний в окне времени ➔ временное действие. По окончании срока действие отменяется (resume, start, теги снимаются).',
    wr_raw_hint:
      'Формат: условие | pause, stop или addtags | теги | strikes=3 window=1h duration=30min announce=130 announce_on=announcing reset_on=complete/successfully (свои настройки у каждого правила; duration=0: навсегда; "": ключевые слова выключены)',
    wr_empty: 'Правил нет: watcher только наблюдает.',
    wr_detect: 'Обнаружение',
    wr_contains: 'содержит',
    wr_ph_text: 'слово или фраза',
    wr_strikes: 'Срабатывания',
    wr_within: 'за',
    wr_strikes_hint: 'Число обнаружений до действия',
    wr_window_hint:
      'Срабатывания забываются после этого времени без обнаружений: 3600, 30min, 1h, 1h30',
    wr_ph_tags: 'тег1, тег2',
    wr_tags_hint: 'Теги торрента через запятую. {time} = время действия',
    wr_for: 'на',
    wr_duration_hint: 'Сколько длится действие до отмены: 3600, 30min, 1h. 0 = навсегда',
    wr_announce: 'анонс',
    wr_announce_hint:
      'Как долго log.announcing остаётся истинным после «announcing» (отсекает ошибки вне анонса): 130, 2min',
    wr_keywords: 'Ключевые слова (строки INFO)',
    wr_announce_on: 'анонс',
    wr_reset_on: 'сброс',
    wr_none: 'нет',
    wr_announce_on_hint:
      'Слова, открывающие анонс (log.announcing). Через /, например announcing. Пусто: выключено',
    wr_reset_on_hint:
      'Слова успешного анонса, сбрасывающие срабатывания правила. Через /, например complete/successfully. Пусто: выключено',
    wr_save: 'Сохранить правила watcher',
    wr_saved: 'Правила watcher сохранены и применены.',
    wr_saved_problems: 'Правила сохранены, пропущено строк: {n}, см. ошибки.',
    wr_status_stopped: 'Остановлен',
    wr_status_tagged: 'С тегом',
    wf_start_log: 'На каждую строку лога',
    wf_start_hint_log:
      'Каждый путь к действию — это правило (условия пути объединены через AND). Каждая строка лога проверяется правилами сверху вниз. Настройки (срабатывания, срок, ключевые слова) находятся в блоке действия.',
    wf_err_watch_action: 'Неизвестное действие: pause, stop или addtags.',
    wf_err_strikes: 'Срабатывания: целое число больше 0.',
    wf_err_duration:
      'Неверный срок: 3600, 90s, 30min, 2h, 1h30, 1d (0 допустим только для duration).',
    wf_err_words: 'Ключевые слова: без кавычек и вертикальной черты (разделяйте через /).',
    help_toggle: 'Справка',
    help_ex: 'Примеры',
    help_how_t: 'Принцип работы',
    help_cond_t: 'Условия',
    help_act_t: 'Действия',
    help_opt_t: 'Настройки каждого правила',
    help_view_t: 'Три режима',
    help_r_how:
      'Каждая строка — правило: условие | действие | параметры. В каждом цикле daemon проходит правила сверху вниз для каждого экземпляра и выполняет действие, если условие истинно. Действие выполняется, только если оно подходит состоянию экземпляра (start для остановленного, pause для работающего…). Строки, начинающиеся с #, — комментарии.',
    help_r_cond:
      '• поле = значение, !=, <, <=, >, >= : сравнение (текст или число)\n• поле ~ текст : содержит, без учёта регистра\n• tags = X или tags != X : у экземпляра есть (или нет) тег X\n• поле = true / false / null : логическое значение\n• поле > default_config.ключ : сравнение с настройкой по умолчанию\n• поле: 1.8 - 2.4 : значение выше порога, случайно выбранного в диапазоне и хранимого до успешного действия\n• AND, OR, NOT и скобки; кавычки для значения с пробелами',
    help_r_act:
      '• start, stop, pause, resume : без параметров\n• addtags, removetags : теги через запятую\n• update : настройка = значение (config.upload_rate = 0 или = default_config.upload_rate)\n• delete : instance, watchfile и/или archive через запятую (archive копирует .torrent в папку архива)\nВнимание: delete необратимо.',
    help_r_view:
      'Список: одна карточка на правило. Workflow: связанные блоки, удобно проверять комбинации наглядно; каждый путь от начала до действия — правило, правила читаются сверху вниз. Текст: файл как есть. При сохранении после изменений в workflow комментарии (#) не сохраняются.',
    help_w_how:
      'Watcher читает логи daemon. Каждая строка лога проверяется каждым правилом сверху вниз. Формат строки: условие | действие | теги | настройки. Правил может быть сколько угодно, у каждого свои настройки. Правило считает срабатывание при каждом обнаружении (та же ошибка, тот же торрент); при нужном числе срабатываний выполняется действие и по окончании срока отменяется. Пока на торренте действует pause или stop, его логи не учитываются; addtags ничего не блокирует: остальные правила продолжают считать, а само правило ждёт, пока его теги не будут сняты.',
    help_w_cond:
      'Поля: log.message, log.error, log.level (заглавными: WARN, ERROR…), log.torrent, log.announcing (истинно во время анонса), затем поля торрента (tags, stats.state…).\n• ~ : содержит, без учёта регистра\n• = и != : равно, не равно\n• AND, OR, NOT и скобки; кавычки для слова или фразы с пробелами',
    help_w_act:
      '• pause : ставит торрент на паузу, в конце возобновляет (resume)\n• stop : останавливает торрент, в конце запускает (start)\n• addtags : добавляет теги (обязательны), в конце снимает\nТеги через запятую; {time} заменяется временем действия (например, 1h05). Без тегов pause и stop добавляют «Err {time}».',
    help_w_opt:
      '• strikes=3 : обнаружений до действия\n• window=1h : если за это время обнаружений нет, срабатывания забываются\n• duration=1h : срок действия до отмены; 0 = навсегда\n• announce=130 : как долго log.announcing остаётся истинным после анонса\n• announce_on=announcing : слова (строки INFO), открывающие анонс, через /\n• reset_on=complete/successfully : слова (строки INFO), сбрасывающие срабатывания правила\n"" выключает ключевые слова. Сроки: 3600, 90s, 30min, 2h, 1h30, 1d. Отсутствующая опция принимает значение по умолчанию.',
    help_w_view:
      'Список: одна карточка на правило. Workflow: проверяйте комбинации наглядно; каждый путь от начала до действия — правило, настройки находятся в блоке действия. Текст: файл как есть. При сохранении после изменений в workflow комментарии (#) не сохраняются.',
  },
};
