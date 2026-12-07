set pagination off
set confirm off
set debuginfod enabled off
set startup-with-shell off
set breakpoint pending on
set print thread-events off
handle SIGPIPE nostop noprint pass
break lasercraft::device_identity::log_connection_failure
commands
silent
printf "\nLASERCRAFT_CONNECTION_FAILURE_STACK\n"
bt 14
continue
end
run
