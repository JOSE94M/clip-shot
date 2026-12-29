__trs_s=$?
[ -n "${__trs_n-}" ] || { __trs_n=0; __trs_h=$(HISTTIMEFORMAT= history 1); export -n PROMPT_COMMAND; }
history -a
__trs_l=$(HISTTIMEFORMAT= history 1); __trs_c=
[ "$__trs_l" = "$__trs_h" ] || __trs_c=${__trs_l:7}
__trs_h=$__trs_l
__trs_c=${__trs_c//\\/\\\\}; __trs_c=${__trs_c//$'\n'/\\n}; __trs_c=${__trs_c//;/\\s}
printf '\e]2;trs;CLAVE;end;%s;%s;%s\a' "$__trs_n" "$__trs_s" "${__trs_c//[[:cntrl:]]/}"
__trs_n=$((__trs_n + 1))
case $PS1 in *CLAVE*) ;; *) PS1='\[\e]8;;trs:CLAVE:$__trs_n\a\]'$PS1'\[\e]8;;\a\]' ;; esac
case ${PS0-} in *CLAVE*) ;; *) PS0='\e]2;trs;CLAVE;run;$__trs_n\a'${PS0-} ;; esac
