# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_pikko_global_optspecs
    string join \n socket= h/help V/version
end

function __fish_pikko_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_pikko_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_pikko_using_subcommand
    set -l cmd (__fish_pikko_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c pikko -n "__fish_pikko_needs_command" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_needs_command" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c pikko -n "__fish_pikko_needs_command" -s V -l version -d 'Print version'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "ask" -d 'Ask for something, for example: pikko ask "brightness up"'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "approve" -d 'Say yes to something that is waiting for your OK'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "decline" -d 'Say no to something that is waiting for your OK'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "undo" -d 'Put back the last change'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "history" -d 'Show what has been done'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "empty-staging" -d 'Permanently empty the area where cleaned-up files wait (asks first)'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "device-only" -d 'Turn "This device only" on or off: on means nothing goes to the cloud'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "tiers" -d 'Show or change what the assistant may do on its own'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "updates" -d 'Show whether Plutos updates itself, or turn that on or off'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "look" -d 'Look at the screen and say what is there'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "do" -d 'Ask Plutos to do something on the screen, for example: pikko do "open the calculator"'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "stop" -d 'Stop what Plutos is doing on the screen'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "pending" -d 'Show what is waiting for your answer'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "screen-access" -d 'Let Plutos see and use the screen, or stop it. Without a word: show which'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "pap" -d 'See what the assistant sees on the screen'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "models" -d 'Show or choose the model that reads your screen'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "connectors" -d 'Show the services the assistant may use (connectors), or add or remove one'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "completions" -d 'Print tab completion for your shell, for example: pikko completions bash > ~/.local/share/bash-completion/completions/pikko'
complete -c pikko -n "__fish_pikko_needs_command" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand ask" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand ask" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand approve" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand approve" -l always -d 'Keep the yes (an app\'s first-use question: "Always")'
complete -c pikko -n "__fish_pikko_using_subcommand approve" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand decline" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand decline" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand undo" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand undo" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand history" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand history" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand empty-staging" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand empty-staging" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand device-only" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand device-only" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and not __fish_seen_subcommand_from ok set help" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and not __fish_seen_subcommand_from ok set help" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and not __fish_seen_subcommand_from ok set help" -f -a "ok" -d 'Confirm your settings after I found them damaged'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and not __fish_seen_subcommand_from ok set help" -f -a "set" -d 'For example: pikko tiers set display.brightness asks first'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and not __fish_seen_subcommand_from ok set help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and __fish_seen_subcommand_from ok" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and __fish_seen_subcommand_from ok" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and __fish_seen_subcommand_from set" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and __fish_seen_subcommand_from set" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and __fish_seen_subcommand_from help" -f -a "ok" -d 'Confirm your settings after I found them damaged'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and __fish_seen_subcommand_from help" -f -a "set" -d 'For example: pikko tiers set display.brightness asks first'
complete -c pikko -n "__fish_pikko_using_subcommand tiers; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -f -a "status" -d 'Show whether automatic updates are on, this version and the last check'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -f -a "on" -d 'Let Plutos install its own updates (the default)'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -f -a "off" -d 'Stop automatic updates. On Ubuntu this needs: sudo pikko updates off'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -f -a "channel" -d 'Show or change the update channel (Ubuntu): stable, or testing for builds to try before a release. Changing it needs: sudo pikko updates channel testing'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -f -a "now" -d 'Update Plutos right now and say what happened (Ubuntu). Needs: sudo pikko updates now'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and not __fish_seen_subcommand_from status on off channel now help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from status" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from status" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from on" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from on" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from off" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from off" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from channel" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from channel" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from now" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from now" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from help" -f -a "status" -d 'Show whether automatic updates are on, this version and the last check'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from help" -f -a "on" -d 'Let Plutos install its own updates (the default)'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from help" -f -a "off" -d 'Stop automatic updates. On Ubuntu this needs: sudo pikko updates off'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from help" -f -a "channel" -d 'Show or change the update channel (Ubuntu): stable, or testing for builds to try before a release. Changing it needs: sudo pikko updates channel testing'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from help" -f -a "now" -d 'Update Plutos right now and say what happened (Ubuntu). Needs: sudo pikko updates now'
complete -c pikko -n "__fish_pikko_using_subcommand updates; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand look" -l window -d 'Only this window' -r
complete -c pikko -n "__fish_pikko_using_subcommand look" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand look" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c pikko -n "__fish_pikko_using_subcommand do" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand do" -l even-while-sharing -d 'Allow this even while the screen is shared or a call is on'
complete -c pikko -n "__fish_pikko_using_subcommand do" -l show-me -d 'Do it yourself: Plutos points at each step and waits for you to do it. It never clicks or types'
complete -c pikko -n "__fish_pikko_using_subcommand do" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c pikko -n "__fish_pikko_using_subcommand stop" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand stop" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand pending" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand pending" -l ids -d 'Print only the ids, one per line'
complete -c pikko -n "__fish_pikko_using_subcommand pending" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand screen-access" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand screen-access" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand pap; and not __fish_seen_subcommand_from dump help" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand pap; and not __fish_seen_subcommand_from dump help" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand pap; and not __fish_seen_subcommand_from dump help" -f -a "dump" -d 'Print the screen as the assistant reads it, as JSON. Passwords and private windows are left out. Nothing leaves this computer'
complete -c pikko -n "__fish_pikko_using_subcommand pap; and not __fish_seen_subcommand_from dump help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand pap; and __fish_seen_subcommand_from dump" -l window -d 'Only the window with this title' -r
complete -c pikko -n "__fish_pikko_using_subcommand pap; and __fish_seen_subcommand_from dump" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand pap; and __fish_seen_subcommand_from dump" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand pap; and __fish_seen_subcommand_from help" -f -a "dump" -d 'Print the screen as the assistant reads it, as JSON. Passwords and private windows are left out. Nothing leaves this computer'
complete -c pikko -n "__fish_pikko_using_subcommand pap; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand models; and not __fish_seen_subcommand_from set help" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand models; and not __fish_seen_subcommand_from set help" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand models; and not __fish_seen_subcommand_from set help" -f -a "set" -d 'For example: pikko models set cloud_vision_model <id>'
complete -c pikko -n "__fish_pikko_using_subcommand models; and not __fish_seen_subcommand_from set help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand models; and __fish_seen_subcommand_from set" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand models; and __fish_seen_subcommand_from set" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand models; and __fish_seen_subcommand_from help" -f -a "set" -d 'For example: pikko models set cloud_vision_model <id>'
complete -c pikko -n "__fish_pikko_using_subcommand models; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -f -a "list" -d 'Show each connector and its tools'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -f -a "add" -d 'Add a remote MCP server by its address, for example: pikko connectors add https://example.com/mcp'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -f -a "remove" -d 'Remove a connector, its tools and its saved token'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -f -a "allow-changes" -d 'Let a connector\'s tools change things (each change still asks), or take that back. A new connector may only read'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -f -a "refresh" -d 'List a connector\'s tools again and accept what they say now'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and not __fish_seen_subcommand_from list add remove allow-changes refresh help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from list" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from add" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from add" -l token -d 'Read the token the service gave you from standard input (it goes straight to the keyring)'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from add" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from remove" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from remove" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from allow-changes" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from allow-changes" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from refresh" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from refresh" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from help" -f -a "list" -d 'Show each connector and its tools'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from help" -f -a "add" -d 'Add a remote MCP server by its address, for example: pikko connectors add https://example.com/mcp'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from help" -f -a "remove" -d 'Remove a connector, its tools and its saved token'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from help" -f -a "allow-changes" -d 'Let a connector\'s tools change things (each change still asks), or take that back. A new connector may only read'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from help" -f -a "refresh" -d 'List a connector\'s tools again and accept what they say now'
complete -c pikko -n "__fish_pikko_using_subcommand connectors; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand completions" -l socket -d 'Where the assistant is listening (normally found automatically)' -r -F
complete -c pikko -n "__fish_pikko_using_subcommand completions" -s h -l help -d 'Print help'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "ask" -d 'Ask for something, for example: pikko ask "brightness up"'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "approve" -d 'Say yes to something that is waiting for your OK'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "decline" -d 'Say no to something that is waiting for your OK'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "undo" -d 'Put back the last change'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "history" -d 'Show what has been done'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "empty-staging" -d 'Permanently empty the area where cleaned-up files wait (asks first)'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "device-only" -d 'Turn "This device only" on or off: on means nothing goes to the cloud'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "tiers" -d 'Show or change what the assistant may do on its own'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "updates" -d 'Show whether Plutos updates itself, or turn that on or off'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "look" -d 'Look at the screen and say what is there'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "do" -d 'Ask Plutos to do something on the screen, for example: pikko do "open the calculator"'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "stop" -d 'Stop what Plutos is doing on the screen'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "pending" -d 'Show what is waiting for your answer'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "screen-access" -d 'Let Plutos see and use the screen, or stop it. Without a word: show which'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "pap" -d 'See what the assistant sees on the screen'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "models" -d 'Show or choose the model that reads your screen'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "connectors" -d 'Show the services the assistant may use (connectors), or add or remove one'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "completions" -d 'Print tab completion for your shell, for example: pikko completions bash > ~/.local/share/bash-completion/completions/pikko'
complete -c pikko -n "__fish_pikko_using_subcommand help; and not __fish_seen_subcommand_from ask approve decline undo history empty-staging device-only tiers updates look do stop pending screen-access pap models connectors completions help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from tiers" -f -a "ok" -d 'Confirm your settings after I found them damaged'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from tiers" -f -a "set" -d 'For example: pikko tiers set display.brightness asks first'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from updates" -f -a "status" -d 'Show whether automatic updates are on, this version and the last check'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from updates" -f -a "on" -d 'Let Plutos install its own updates (the default)'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from updates" -f -a "off" -d 'Stop automatic updates. On Ubuntu this needs: sudo pikko updates off'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from updates" -f -a "channel" -d 'Show or change the update channel (Ubuntu): stable, or testing for builds to try before a release. Changing it needs: sudo pikko updates channel testing'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from updates" -f -a "now" -d 'Update Plutos right now and say what happened (Ubuntu). Needs: sudo pikko updates now'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from pap" -f -a "dump" -d 'Print the screen as the assistant reads it, as JSON. Passwords and private windows are left out. Nothing leaves this computer'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from models" -f -a "set" -d 'For example: pikko models set cloud_vision_model <id>'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from connectors" -f -a "list" -d 'Show each connector and its tools'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from connectors" -f -a "add" -d 'Add a remote MCP server by its address, for example: pikko connectors add https://example.com/mcp'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from connectors" -f -a "remove" -d 'Remove a connector, its tools and its saved token'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from connectors" -f -a "allow-changes" -d 'Let a connector\'s tools change things (each change still asks), or take that back. A new connector may only read'
complete -c pikko -n "__fish_pikko_using_subcommand help; and __fish_seen_subcommand_from connectors" -f -a "refresh" -d 'List a connector\'s tools again and accept what they say now'
