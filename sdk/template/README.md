# belt

Shows and sets the speed of a conveyor belt, from a cell of
[cellsh](https://github.com/styrops/cellsh).

    belt status
    belt speed 60

Write the address of the belt in `/etc/belt` in the cell, and in `common.rules` of the cell, outside:

    site belt http://10.0.0.5
      local

`make test` runs it in a real cell with a made-up belt. `make package` makes a package and prints how
to install it.
