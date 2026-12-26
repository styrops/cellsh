# heatpump

An example of a program that other cells talk to: a heat pump that is only simulated. It tells its
temperature and takes a new setpoint. [Networks](../../docs/NETWORKS.md) explains what happens.

    make test       runs it in a real cell, with another cell that asks
    make package    makes a package and prints how to install it

Then, with the cells `agent` and `pump` in a network:

    cellsh pump -c heatpump                                            in one terminal
    cellsh agent -c 'wget -qO- cell://pump/temperature?follow'         in another

`agent` needs an `allow` for it too. The one in `tests/cell.rs` will do.
